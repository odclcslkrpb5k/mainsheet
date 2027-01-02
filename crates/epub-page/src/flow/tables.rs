//! Tables: which cell stands in which columns and rows, how wide and high those are, and where it all goes (CSS 2.1 §17).

use super::columns::{Column, Span, settle, share, wants};
use super::{
    Area, At, Down, Fragment, Head, Making, Pads, add, drawn_borders, half, hold_width, inner, less,
};
use crate::{BoxId, Error, Group, Inside, Row, Table, push, spend};
use mainsheet_css::{Align, CaptionSide, Direction, Px, Size, Style};

/// Units of work for a cell, and for each column that it goes over, each time that all are gone through.
const CELL_WORK: u64 = 300;
const ROW_WORK: u64 = 60;
/// The most columns of a table. Each row is gone through by columns.
const MAX_COLUMNS: usize = 2000;
/// The most places of a grid whose borders are one where cells meet, of 8 bytes: in a larger one each cell has its own.
const MAX_JOINED: usize = 1 << 22;

/// A cell in its place.
#[derive(Debug, Clone, Copy)]
struct Place {
    block: BoxId,
    row: usize,
    /// Of those columns in which any cell begins.
    first: usize,
    count: usize,
    rows: usize,
    pads: Pads,
}

/// A table's cells in their places, and its columns.
#[derive(Debug, Default)]
pub(super) struct Grid {
    cells: Vec<Place>,
    rows: usize,
    columns: Vec<Column>,
    /// Between cells, across and down.
    spacing: (Px, Px),
    /// What is around all cells.
    pads: Pads,
}

fn parts(px: Px) -> i64 {
    px.parts().into()
}

/// A length of so many parts.
fn length(parts: i64) -> Px {
    Px::from_parts(i32::try_from(parts).unwrap_or(if parts < 0 { i32::MIN } else { i32::MAX }))
}

impl Making<'_, '_> {
    /// Finds the grid of a table, and what its columns want. Percent of its padding are of `room`.
    fn grid(&mut self, id: BoxId, table: &Table, room: Option<Px>) -> Result<Grid, Error> {
        let styled = self.measure.styled;
        let Some(block) = self.measure.boxes.get(id) else { return Ok(Grid::default()) };
        let style = styled.style_of(block.style);
        let is_joined = style.has_collapsed_borders;
        let mut grid = Grid {
            spacing: if is_joined { Default::default() } else { style.border_spacing },
            pads: if block.is_nameless { Pads::default() } else { Pads::new(style, room) },
            ..Grid::default()
        };
        self.places(table, &mut grid)?;
        if is_joined {
            let own = if block.is_nameless { [Px::default(); 4] } else { drawn_borders(style) };
            self.join(own, &mut grid)?;
        }
        if style.is_fixed_table && style.width != Size::Auto && !block.is_nameless {
            self.fixed_columns(table, &mut grid);
        } else {
            self.columns(table, &mut grid)?;
        }
        Ok(grid)
    }

    /// Gives each cell its columns and rows (HTML §4.9.12). Columns in which no cell begins are none.
    fn places(&mut self, table: &Table, grid: &mut Grid) -> Result<(), Error> {
        // For each column, how many rows the cell above still goes down.
        let mut busy: Vec<u32> = Vec::new();
        let mut begun: Vec<usize> = Vec::new();
        // For each row, how many there are of its group from it on.
        let count = u64::try_from(table.rows.len()).unwrap_or(u64::MAX);
        spend(self.measure.meter, count.saturating_mul(ROW_WORK))?;
        let mut lefts: Vec<usize> = Vec::new();
        lefts.try_reserve_exact(table.rows.len()).map_err(|_e| Error::OutOfMemory)?;
        let mut behind: Option<(u32, usize)> = None;
        for row in table.rows.iter().rev() {
            let left = behind.filter(|(group, _)| *group == row.group).map_or(0, |(_, left)| left);
            let left = left.saturating_add(1);
            behind = Some((row.group, left));
            lefts.push(left);
        }
        lefts.reverse();
        for kind in [Group::Head, Group::Body, Group::Foot] {
            for (row, &left) in table.rows.iter().zip(&lefts) {
                if self::kind(table, row) != kind {
                    continue;
                }
                // No cell goes out of its group.
                let mut column = 0usize;
                for cell in &row.cells {
                    while busy.get(column).is_some_and(|rows| *rows > 0) {
                        column = column.saturating_add(1);
                    }
                    let count = usize::try_from(cell.columns).unwrap_or(1);
                    let end = column.saturating_add(count);
                    if end > MAX_COLUMNS {
                        // (What else is in the row is not shown, and that is told.)
                        self.flow.is_cut = true;
                        break;
                    }
                    let work = u64::try_from(count).unwrap_or(u64::MAX).saturating_add(CELL_WORK);
                    spend(self.measure.meter, work)?;
                    if busy.len() < end {
                        busy.try_reserve(end.saturating_sub(busy.len()))
                            .map_err(|_e| Error::OutOfMemory)?;
                        busy.resize(end, 0);
                    }
                    let rows = usize::try_from(cell.rows).unwrap_or(0);
                    let rows = if rows == 0 { left } else { rows.min(left) };
                    for slot in busy.get_mut(column..end).unwrap_or_default() {
                        *slot = u32::try_from(rows).unwrap_or(u32::MAX);
                    }
                    let style = self.style_of_box(cell.block);
                    let pads = style.map_or_else(Pads::default, |style| Pads::new(style, None));
                    let place = Place {
                        block: cell.block,
                        row: grid.rows,
                        first: column,
                        count,
                        rows,
                        pads,
                    };
                    push(&mut grid.cells, place)?;
                    push(&mut begun, column)?;
                    column = end;
                }
                spend(self.measure.meter, u64::try_from(busy.len()).unwrap_or(u64::MAX))?;
                for rows in &mut busy {
                    *rows = rows.saturating_sub(1);
                }
                grid.rows = grid.rows.saturating_add(1);
            }
        }
        paranoid_unicode::sort(&mut begun, |a, b| a <= b);
        begun.dedup();
        for cell in &mut grid.cells {
            let end =
                begun.partition_point(|column| *column < cell.first.saturating_add(cell.count));
            cell.first = begun.partition_point(|column| *column < cell.first);
            cell.count = end.saturating_sub(cell.first);
        }
        grid.columns.try_reserve_exact(begun.len()).map_err(|_e| Error::OutOfMemory)?;
        grid.columns.resize(begun.len(), Column::default());
        Ok(())
    }

    /// The style of a cell, if it has one of its own.
    fn style_of_box(&self, id: BoxId) -> Option<&Style> {
        let block = self.measure.boxes.get(id).filter(|block| !block.is_nameless)?;
        Some(self.measure.styled.style_of(block.style))
    }

    /// Borders that are one where cells meet (CSS 2.1 §17.6.2): the widest of both counts, and each cell has half of it.
    fn join(&mut self, own: [Px; 4], grid: &mut Grid) -> Result<(), Error> {
        let (rows, columns) = (grid.rows, grid.columns.len());
        // The widest border on each line between two places of the grid: those that go across, and those that go down.
        let count = rows.saturating_add(1).saturating_mul(columns.saturating_add(1));
        if count > MAX_JOINED {
            return Ok(());
        }
        spend(self.measure.meter, u64::try_from(count).unwrap_or(u64::MAX).saturating_mul(4))?;
        let line = || -> Result<Vec<Px>, Error> {
            let mut line = Vec::new();
            line.try_reserve_exact(count).map_err(|_e| Error::OutOfMemory)?;
            line.resize(count, Px::default());
            Ok(line)
        };
        let (mut across, mut down) = (line()?, line()?);
        let at = |row: usize, column: usize| {
            row.saturating_mul(columns.saturating_add(1)).saturating_add(column)
        };
        let raise = |line: &mut Vec<Px>, at: usize, width: Px| {
            if let Some(slot) = line.get_mut(at) {
                *slot = (*slot).max(width);
            }
        };
        let [top, right, bottom, left] = own;
        for column in 0..columns {
            raise(&mut across, at(0, column), top);
            raise(&mut across, at(rows, column), bottom);
        }
        for row in 0..rows {
            raise(&mut down, at(row, 0), left);
            raise(&mut down, at(row, columns), right);
        }
        for cell in &grid.cells {
            let Some(style) = self.style_of_box(cell.block) else { continue };
            let [top, right, bottom, left] = drawn_borders(style);
            let (end, below) =
                (cell.first.saturating_add(cell.count), cell.row.saturating_add(cell.rows));
            for column in cell.first..end {
                raise(&mut across, at(cell.row, column), top);
                raise(&mut across, at(below, column), bottom);
            }
            for row in cell.row..below {
                raise(&mut down, at(row, cell.first), left);
                raise(&mut down, at(row, end), right);
            }
        }
        let widest = |line: &[Px], all: &mut dyn Iterator<Item = usize>| {
            half(all.filter_map(|at| line.get(at)).copied().max().unwrap_or_default())
        };
        for place in 0..grid.cells.len() {
            let Some(&cell) = grid.cells.get(place) else { break };
            let (end, below) =
                (cell.first.saturating_add(cell.count), cell.row.saturating_add(cell.rows));
            let goes = u64::try_from(cell.count.saturating_add(cell.rows)).unwrap_or(u64::MAX);
            spend(self.measure.meter, goes.saturating_mul(8))?;
            let Some(style) = self.style_of_box(cell.block) else { continue };
            let padding = |size: Size| size.of(None).unwrap_or_default();
            let pads = Pads {
                top: add(
                    padding(style.padding_top),
                    widest(&across, &mut (cell.first..end).map(|column| at(cell.row, column))),
                ),
                bottom: add(
                    padding(style.padding_bottom),
                    widest(&across, &mut (cell.first..end).map(|column| at(below, column))),
                ),
                left: add(
                    padding(style.padding_left),
                    widest(&down, &mut (cell.row..below).map(|row| at(row, cell.first))),
                ),
                right: add(
                    padding(style.padding_right),
                    widest(&down, &mut (cell.row..below).map(|row| at(row, end))),
                ),
            };
            if let Some(slot) = grid.cells.get_mut(place) {
                slot.pads = pads;
            }
        }
        // The other halves of the outermost lie around the cells; there is no padding.
        grid.pads = Pads {
            top: widest(&across, &mut (0..columns).map(|column| at(0, column))),
            bottom: widest(&across, &mut (0..columns).map(|column| at(rows, column))),
            left: widest(&down, &mut (0..rows).map(|row| at(row, 0))),
            right: widest(&down, &mut (0..rows).map(|row| at(row, columns))),
        };
        Ok(())
    }

    /// What is said of a cell's width, or of a column's.
    fn said(style: &Style, pads: Pads) -> Column {
        match style.width {
            Size::Percent(percent) if percent > 0.0 => {
                Column { percent: Some(percent), ..Column::default() }
            }
            Size::Fixed(width) if width > Px::default() => {
                let inner = inner(style, Some(width), pads.across()).unwrap_or_default();
                let most = parts(add(inner, pads.across()));
                Column { most, is_fixed: true, ..Column::default() }
            }
            Size::Percent(_) | Size::Fixed(_) | Size::Auto => Column::default(),
        }
    }

    /// Each of the table's columns that something is said of, and its number.
    fn said_columns(&self, table: &Table, count: usize) -> Vec<(usize, Column)> {
        let mut said = Vec::new();
        let mut at = 0usize;
        for &(style, span) in &table.columns {
            let own = Self::said(self.measure.styled.style_of(style), Pads::default());
            let end = at.saturating_add(usize::try_from(span).unwrap_or(1));
            said.extend((at..end.min(count)).map(|at| (at, own)));
            at = end;
        }
        said
    }

    /// Columns as wide as what is in them asks for.
    fn columns(&mut self, table: &Table, grid: &mut Grid) -> Result<(), Error> {
        for (at, said) in self.said_columns(table, grid.columns.len()) {
            if let Some(column) = grid.columns.get_mut(at) {
                *column = said;
            }
        }
        let mut spans = Vec::new();
        for cell in &grid.cells {
            let (least, most) = self.widths(cell.block)?;
            let style = self.style_of_box(cell.block);
            let beside = cell.pads.across();
            let floor = style.and_then(|style| inner(style, style.min_width.of(None), beside));
            let least = least.max(floor.unwrap_or_default());
            let said = style.map_or_else(Column::default, |style| Self::said(style, cell.pads));
            let least = parts(add(least, beside));
            let most = if said.is_fixed { said.most } else { parts(add(most, beside)) }.max(least);
            let wants = Column { least, most, ..said };
            if cell.count != 1 {
                push(&mut spans, Span { first: cell.first, count: cell.count, wants })?;
                continue;
            }
            let Some(column) = grid.columns.get_mut(cell.first) else { continue };
            column.least = column.least.max(least);
            if wants.is_fixed {
                column.most = if column.is_fixed { column.most.max(most) } else { most };
                column.is_fixed = true;
            } else if !column.is_fixed {
                column.most = column.most.max(most);
            }
            if let Some(percent) = wants.percent {
                column.percent = Some(column.percent.unwrap_or(0.0).max(percent));
            }
        }
        // A span looks at each of its columns a few times.
        let goes = spans.iter().fold(0u64, |all, span| {
            all.saturating_add(
                u64::try_from(grid.columns.len().saturating_add(span.count)).unwrap_or(0),
            )
        });
        spend(self.measure.meter, goes.saturating_mul(CELL_WORK))?;
        settle(&mut grid.columns, &mut spans, parts(grid.spacing.0));
        Ok(())
    }

    /// Columns by what their elements or the first row say, whatever is in them (CSS 2.1 §17.5.2.1).
    fn fixed_columns(&self, table: &Table, grid: &mut Grid) {
        for (at, said) in self.said_columns(table, grid.columns.len()) {
            if let Some(column) = grid.columns.get_mut(at) {
                *column = said;
            }
        }
        for cell in grid.cells.iter().filter(|cell| cell.row == 0) {
            let Some(style) = self.style_of_box(cell.block) else { continue };
            let said = Self::said(style, cell.pads);
            let Some(part) =
                grid.columns.get_mut(cell.first..cell.first.saturating_add(cell.count))
            else {
                continue;
            };
            let count = i64::try_from(part.len()).unwrap_or(i64::MAX).max(1);
            let share = f64::from(u32::try_from(part.len()).unwrap_or(u32::MAX).max(1));
            for column in
                part.iter_mut().filter(|column| column.percent.is_none() && !column.is_fixed)
            {
                column.most = said.most.checked_div(count).unwrap_or(0);
                column.is_fixed = said.is_fixed;
                column.percent = said.percent.map(|percent| percent / share);
            }
        }
        for column in &mut grid.columns {
            column.least = if column.is_fixed { column.most } else { 0 };
        }
    }

    /// How narrow a table can be and how wide it would like to be, with its borders and without its margins.
    pub(super) fn table_widths(&mut self, id: BoxId, table: &Table) -> Result<(Px, Px), Error> {
        let grid = self.grid(id, table, None)?;
        let (least, most) = wants(&grid.columns);
        let beside = grid.beside();
        let (mut least, mut most) =
            (length(least.saturating_add(beside)), length(most.saturating_add(beside)));
        if let Some(style) = self.style_of_box(id) {
            if let Size::Fixed(_) = style.width {
                let stated =
                    inner(style, style.width.of(None), grid.pads.across()).unwrap_or_default();
                least = least.max(add(stated, grid.pads.across()));
                most = least;
            }
            if let Some(floor) = style.min_width.of(None) {
                (least, most) = (least.max(floor), most.max(floor));
            }
        }
        for caption in &table.captions {
            least = least.max(self.outer(*caption)?.0);
        }
        Ok((least, most.max(least)))
    }

    /// How wide a table is in a room, with its borders and without its margins.
    pub(super) fn table_width(&mut self, id: BoxId, room: Px, margins: Px) -> Result<Px, Error> {
        let (least, most) = self.widths(id)?;
        let Some(style) = self.style_of_box(id) else { return Ok(most.min(room).max(least)) };
        let pads = |room| Pads::new(style, room).across();
        let is_joined = style.has_collapsed_borders;
        // Percent of paddings count for nothing until the room is known.
        let more = if is_joined { Px::default() } else { less(pads(Some(room)), pads(None)) };
        let (least, most) = (add(least, more), add(most, more));
        let stated = match style.width {
            Size::Auto => None,
            Size::Fixed(_) | Size::Percent(_) => {
                let pads = Pads::new(style, Some(room));
                let width = inner(style, style.width.of(Some(room)), pads.across());
                width.map(|width| {
                    let pads = if style.has_collapsed_borders { Pads::default() } else { pads };
                    add(
                        width,
                        if style.is_border_box { Pads::new(style, Some(room)) } else { pads }
                            .across(),
                    )
                })
            }
        };
        let width = stated.unwrap_or_else(|| most.min(less(room, margins)));
        Ok(hold_width(style, width, room, Pads::default()).max(least))
    }

    /// Lays a table of a width out, with its captions. `around` is how wide what it is in is.
    pub(super) fn table(
        &mut self,
        id: BoxId,
        (x, width, around): (Px, Px, Px),
        at: &mut At,
        out: &mut Fragment,
    ) -> Result<(), Error> {
        let Some(block) = self.measure.boxes.get(id) else { return Ok(()) };
        let Inside::Table(table) = &block.inside else { return Ok(()) };
        let grid = self.grid(id, table, Some(around))?;
        self.captions(table, CaptionSide::Top, (x, width), at, out)?;
        let style = self.measure.styled.style_of(block.style);
        let top = at.y;
        let place = out.areas.len();
        push(&mut out.areas, Area { of: id, x, top, width, height: 0 })?;
        let room = parts(width).saturating_sub(grid.beside()).max(0);
        let widths = share(room, &grid.columns);
        // Where each column begins, and where the last one ends, from the table's left: each has the spacing before it.
        let gap = parts(grid.spacing.0);
        let mut lefts = Vec::new();
        let mut left = parts(grid.pads.left).saturating_add(gap);
        for width in widths.iter().chain([&0]) {
            push(&mut lefts, left)?;
            left = left.saturating_add(*width).saturating_add(gap);
        }
        let laid = self.cells(&grid, (&lefts, gap))?;
        let mut heights = self.row_heights(table, &grid, &laid)?;
        let stated = inner(style, style.height.of(None), grid.pads.down());
        if let Some(stated) = stated.filter(|_| !block.is_nameless) {
            grow(&mut heights, parts(stated), parts(grid.spacing.1));
        }
        let first = at.y.saturating_add(parts(grid.pads.top));
        let tops = tops(first, &heights, parts(grid.spacing.1))?;
        let heads = table.rows.iter().filter(|row| kind(table, row) == Group::Head).count();
        if let (Some(&top), Some(&bottom), Some(&end)) =
            (tops.first(), tops.get(heads), tops.last())
            && heads > 0
            && bottom < end
        {
            push(&mut out.heads, Head { top, bottom, end })?;
        }
        let is_backward = style.direction == Direction::Rtl;
        for (cell, (fragment, high, base)) in grid.cells.iter().zip(laid) {
            let below = cell.row.saturating_add(cell.rows);
            let (Some(&top), Some(&end)) = (tops.get(cell.row), tops.get(below)) else { continue };
            let Some(&left) = lefts.get(cell.first) else { continue };
            let Some(&right) = lefts.get(cell.first.saturating_add(cell.count)) else { continue };
            let wide = right.saturating_sub(gap).saturating_sub(left);
            let left = if is_backward {
                parts(width).saturating_sub(left).saturating_sub(wide)
            } else {
                left
            };
            let height = end.saturating_sub(parts(grid.spacing.1)).saturating_sub(top);
            let free = height.saturating_sub(high).max(0);
            let align = self.style_of_box(cell.block).map(|style| style.vertical_align);
            let lower = match align {
                Some(Align::Middle) => free / 2,
                Some(Align::Bottom) => free,
                Some(Align::Top) => 0,
                // On one line with the letters of the row's other cells.
                _ => base.lower.min(free),
            };
            let x = add(x, length(left));
            push(&mut out.areas, Area { of: cell.block, x, top, width: length(wide), height })?;
            let down = top.saturating_add(parts(cell.pads.top)).saturating_add(lower);
            if out.first_base.is_none() && cell.row == 0 {
                out.first_base = base.own.map(|own| down.saturating_add(own));
            }
            let id = self.add(fragment)?;
            push(&mut out.inner, (add(x, cell.pads.left), down, id))?;
        }
        let end = tops.last().copied().unwrap_or(first);
        at.y = end.saturating_add(parts(grid.pads.bottom));
        if let Some(area) = out.areas.get_mut(place) {
            area.height = at.y.saturating_sub(top);
        }
        self.captions(table, CaptionSide::Bottom, (x, width), at, out)
    }

    fn captions(
        &mut self,
        table: &Table,
        side: CaptionSide,
        (x, width): (Px, Px),
        at: &mut At,
        out: &mut Fragment,
    ) -> Result<(), Error> {
        for caption in &table.captions {
            let Some(block) = self.measure.boxes.get(*caption) else { continue };
            if self.measure.styled.style_of(block.style).caption_side != side {
                continue;
            }
            // It keeps to itself, but its margins do not fall together with any.
            let around = std::mem::take(&mut self.floats);
            let (mut own, mut inner) = (At::top(), Fragment::default());
            let done = self.block(*caption, (Px::default(), width), &mut own, &mut inner);
            let done = done.and_then(|()| self.settle(&mut own, &mut inner));
            inner.height = own.y.max(self.floats.bottom(self.measure.meter)?);
            self.floats = around;
            done?;
            let height = inner.height;
            let id = self.add(inner)?;
            push(&mut out.inner, (x, at.y, id))?;
            at.go_down(height);
        }
        Ok(())
    }

    /// Lays out what is in each cell: that, how high the cell is, and where its letters stand.
    fn cells(
        &mut self,
        grid: &Grid,
        (lefts, gap): (&[i64], i64),
    ) -> Result<Vec<(Fragment, Down, Base)>, Error> {
        let mut laid = Vec::new();
        for cell in &grid.cells {
            let begin = lefts.get(cell.first).copied().unwrap_or(0);
            let end = lefts.get(cell.first.saturating_add(cell.count)).copied().unwrap_or(begin);
            let wide = length(end.saturating_sub(gap).saturating_sub(begin));
            let fragment =
                self.apart(cell.block, less(wide, cell.pads.across()).max(Px::default()))?;
            let stated = self
                .style_of_box(cell.block)
                .and_then(|style| inner(style, style.height.of(None), cell.pads.down()));
            let high = fragment.height.max(stated.map_or(0, parts));
            let high = high.saturating_add(parts(cell.pads.down()));
            let own = fragment.first_base;
            push(&mut laid, (fragment, high, Base { own, lower: 0 }))?;
        }
        // Cells of a row stand with their first lines at one height, if nothing else is said (§17.5.3).
        let mut first = vec![0i64; grid.rows];
        let is_based = |making: &Self, cell: &Place| {
            let align = making.style_of_box(cell.block).map(|style| style.vertical_align);
            !matches!(align, Some(Align::Top | Align::Middle | Align::Bottom))
        };
        let base =
            |cell: &Place, own: Option<Down>| Some(own?.saturating_add(parts(cell.pads.top)));
        for (cell, (_, _, own)) in grid.cells.iter().zip(&laid) {
            if is_based(self, cell)
                && let (Some(base), Some(row)) = (base(cell, own.own), first.get_mut(cell.row))
            {
                *row = (*row).max(base);
            }
        }
        for (cell, (_, high, own)) in grid.cells.iter().zip(&mut laid) {
            if is_based(self, cell)
                && let (Some(base), Some(row)) = (base(cell, own.own), first.get(cell.row))
            {
                own.lower = row.saturating_sub(base);
                *high = high.saturating_add(own.lower);
            }
        }
        Ok(laid)
    }

    /// How high each row is.
    fn row_heights(
        &self,
        table: &Table,
        grid: &Grid,
        laid: &[(Fragment, Down, Base)],
    ) -> Result<Vec<i64>, Error> {
        let mut heights = Vec::new();
        for kind in [Group::Head, Group::Body, Group::Foot] {
            for row in &table.rows {
                if self::kind(table, row) != kind {
                    continue;
                }
                let stated =
                    row.style.and_then(|id| self.measure.styled.style_of(id).height.of(None));
                push(&mut heights, stated.map_or(0, parts))?;
            }
        }
        let cells = || grid.cells.iter().zip(laid);
        for (cell, (_, high, _)) in cells().filter(|(cell, _)| cell.rows == 1) {
            if let Some(row) = heights.get_mut(cell.row) {
                *row = (*row).max(*high);
            }
        }
        // What a cell that goes over several still lacks, the last of them gives.
        for (cell, (_, high, _)) in cells().filter(|(cell, _)| cell.rows > 1) {
            let end = cell.row.saturating_add(cell.rows);
            let Some(rows) = heights.get_mut(cell.row..end) else { continue };
            let gaps = i64::try_from(cell.rows.saturating_sub(1)).unwrap_or(0);
            let there = sum(rows).saturating_add(gaps.saturating_mul(parts(grid.spacing.1)));
            if let Some(last) = rows.last_mut() {
                *last = last.saturating_add(high.saturating_sub(there).max(0));
            }
        }
        Ok(heights)
    }
}

/// Whether a row stands at the head of its table, at its foot, or between.
fn kind(table: &Table, row: &Row) -> Group {
    let own = usize::try_from(row.group).ok().and_then(|at| table.groups.get(at));
    own.map_or(Group::Body, |own| own.0)
}

/// Where the letters of a cell's first line stand, and how much lower they are put.
#[derive(Debug, Clone, Copy)]
struct Base {
    own: Option<Down>,
    lower: Down,
}

fn sum(all: &[i64]) -> i64 {
    all.iter().fold(0, |all, one| all.saturating_add(*one))
}

/// Makes rows higher until they fill the height that is stated for the table, each by its own.
fn grow(heights: &mut [i64], stated: i64, gap: i64) {
    let gaps = i64::try_from(heights.len().saturating_add(1)).unwrap_or(0).saturating_mul(gap);
    let there = sum(heights);
    let over = stated.saturating_sub(gaps).saturating_sub(there);
    if over <= 0 {
        return;
    }
    let count = i64::try_from(heights.len()).unwrap_or(i64::MAX).max(1);
    for height in heights {
        let part = if there > 0 {
            i128::from(over).saturating_mul(i128::from(*height)).checked_div(i128::from(there))
        } else {
            i128::from(over).checked_div(i128::from(count))
        };
        let part = part.and_then(|part| i64::try_from(part).ok()).unwrap_or(0);
        *height = height.saturating_add(part);
    }
}

/// Where each row begins, and where one behind the last would.
fn tops(first: Down, heights: &[i64], gap: i64) -> Result<Vec<Down>, Error> {
    let mut tops = Vec::new();
    let mut top = first.saturating_add(gap);
    for height in heights {
        push(&mut tops, top)?;
        top = top.saturating_add(*height).saturating_add(gap);
    }
    push(&mut tops, top)?;
    Ok(tops)
}

impl Grid {
    /// What stands beside the columns: spacing, borders and padding.
    fn beside(&self) -> i64 {
        let gaps = i64::try_from(self.columns.len().saturating_add(1)).unwrap_or(0);
        parts(self.pads.across()).saturating_add(gaps.saturating_mul(parts(self.spacing.0)))
    }
}
