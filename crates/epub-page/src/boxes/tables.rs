//! Tables: what their parts are, with those put in that are missing (CSS 2.1 §17.2.1).

use super::{Cell, Flow, Group, Making, NODE_WORK, Row, Table, is_space, whole};
use crate::styled::StyleId;
use crate::{Error, push};
use mainsheet_css::Display;
use mainsheet_epub_syntax::{Node, NodeId};

/// The most columns, and rows, that a cell can span (HTML §4.9.11).
const MAX_COLUMNS: u32 = 1000;
const MAX_ROWS: u32 = 10_000;

/// Which group of rows an element is, if it is one.
fn group(display: Display) -> Option<Group> {
    if display == Display::TableHeaderGroup {
        Some(Group::Head)
    } else if display == Display::TableRowGroup {
        Some(Group::Body)
    } else {
        (display == Display::TableFooterGroup).then_some(Group::Foot)
    }
}

impl Making<'_, '_> {
    /// A table of these nodes, which are all in an element with this style.
    pub(super) fn table(&mut self, style: StyleId, nodes: &[NodeId]) -> Result<Table, Error> {
        let mut table = Table::default();
        let mut rest = nodes;
        while let Some((node, more)) = rest.split_first() {
            let (own, looks) = self.style(*node);
            let is_element = self.name(*node).is_some();
            if is_element && looks.display == Display::None {
                rest = more;
            } else if let Some(group) = group(looks.display).filter(|_| is_element) {
                push(&mut table.groups, (group, Some(own)))?;
                let nodes: Vec<NodeId> = self.tree.children(*node).collect();
                self.rows(own, &nodes, &mut table)?;
                rest = more;
            } else if is_element && looks.display == Display::TableCaption {
                let id = self.block(*node, None)?;
                push(&mut table.captions, id)?;
                rest = more;
            } else if is_element
                && matches!(looks.display, Display::TableColumn | Display::TableColumnGroup)
            {
                self.columns(*node, &mut table)?;
                rest = more;
            } else {
                // Rows without a group, or what is none: up to the next part of the table.
                let is_part = |node: &NodeId| {
                    self.name(*node).is_some()
                        && matches!(
                            self.style(*node).1.display,
                            Display::TableHeaderGroup
                                | Display::TableRowGroup
                                | Display::TableFooterGroup
                                | Display::TableCaption
                                | Display::TableColumn
                                | Display::TableColumnGroup
                        )
                };
                let count = rest.iter().position(is_part).unwrap_or(rest.len());
                let (some, more) = rest.split_at_checked(count).unwrap_or((rest, &[]));
                if some.iter().any(|node| !self.is_blank(*node)) {
                    push(&mut table.groups, (Group::Body, None))?;
                    self.rows(style, some, &mut table)?;
                }
                rest = more;
            }
        }
        Ok(table)
    }

    /// Whether a node shows nothing: spaces, or an element that is not displayed.
    fn is_blank(&self, node: NodeId) -> bool {
        match self.tree.get(node) {
            Some(Node::Text(text)) => text.chars().all(is_space),
            Some(Node::Element(..)) => self.style(node).1.display == Display::None,
            None => true,
        }
    }

    fn columns(&mut self, node: NodeId, table: &mut Table) -> Result<(), Error> {
        self.spend(NODE_WORK)?;
        let is_column = |node: &NodeId| {
            self.name(*node).is_some() && self.style(*node).1.display == Display::TableColumn
        };
        let within: Vec<NodeId> = self.tree.children(node).filter(is_column).collect();
        let all = if within.is_empty() { vec![node] } else { within };
        for node in all {
            self.spend(NODE_WORK)?;
            push(
                &mut table.columns,
                (self.style(node).0, self.span(node, "span", MAX_COLUMNS).max(1)),
            )?;
        }
        Ok(())
    }

    /// Over how many columns or rows something goes.
    fn span(&self, node: NodeId, name: &str, most: u32) -> u32 {
        let said = self.tree.attribute(node, name).and_then(whole);
        said.and_then(|span| u32::try_from(span).ok()).unwrap_or(1).min(most)
    }

    /// The rows of the last group. What is no row stands in one.
    fn rows(&mut self, style: StyleId, nodes: &[NodeId], table: &mut Table) -> Result<(), Error> {
        let group = u32::try_from(table.groups.len()).unwrap_or(u32::MAX).saturating_sub(1);
        let mut rest = nodes;
        while let Some((node, more)) = rest.split_first() {
            let is_row = |making: &Self, node: NodeId| {
                making.name(node).is_some() && making.style(node).1.display == Display::TableRow
            };
            if is_row(self, *node) {
                let own = self.style(*node).0;
                let nodes: Vec<NodeId> = self.tree.children(*node).collect();
                let cells = self.cells(own, &nodes)?;
                push(&mut table.rows, Row { node: Some(*node), style: Some(own), group, cells })?;
                rest = more;
                continue;
            }
            let count = rest.iter().position(|node| is_row(self, *node)).unwrap_or(rest.len());
            let (some, more) = rest.split_at_checked(count).unwrap_or((rest, &[]));
            if some.iter().any(|node| !self.is_blank(*node)) {
                let cells = self.cells(style, some)?;
                push(&mut table.rows, Row { node: None, style: None, group, cells })?;
            }
            rest = more;
        }
        Ok(())
    }

    /// The cells of a row. What is no cell stands in one.
    fn cells(&mut self, style: StyleId, nodes: &[NodeId]) -> Result<Vec<Cell>, Error> {
        self.spend(NODE_WORK)?;
        let mut cells = Vec::new();
        let mut rest = nodes;
        while let Some((node, more)) = rest.split_first() {
            let is_cell = |making: &Self, node: NodeId| {
                making.name(node).is_some() && making.style(node).1.display == Display::TableCell
            };
            if is_cell(self, *node) {
                let block = self.block(*node, None)?;
                let columns = self.span(*node, "colspan", MAX_COLUMNS).max(1);
                let rows = self.span(*node, "rowspan", MAX_ROWS);
                push(&mut cells, Cell { block, columns, rows })?;
                rest = more;
                continue;
            }
            let count = rest.iter().position(|node| is_cell(self, *node)).unwrap_or(rest.len());
            let (some, more) = rest.split_at_checked(count).unwrap_or((rest, &[]));
            if some.iter().any(|node| !self.is_blank(*node)) {
                let mut flow = Flow::new(None);
                self.nodes(some, &mut flow)?;
                let inside = self.finish(style, flow)?;
                let block = self.nameless(style, inside)?;
                push(&mut cells, Cell { block, columns: 1, rows: 1 })?;
            }
            rest = more;
        }
        Ok(cells)
    }
}
