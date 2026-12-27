//! Images (§4.10, §8.1). Their samples come from files, strings or procedures, in as many turns as it takes, and go on to
//! the page a piece at a time: nothing holds a whole image.

use std::rc::Rc;

use mainsheet_ps_page::{Colour, Mask, Picture, Samples};
use mainsheet_raster::Transform;

use super::colour::Space;
use super::font::entry;
use super::transfer::Curves;
use crate::error::Error;
use crate::files::More;
use crate::held::Held;
use crate::machine::{Done, End, Frame, Halt, Machine};
use crate::object::{Access, DictId, FileId, Object, Part};

/// The group, as the table in `ops.rs` has it.
pub(super) const OPERATORS: super::Group = &[
    ("image", |m| {
        if let Object::Dict { .. } = m.operands.peek(0)? {
            let dict = m.pop_dict(Access::ReadOnly)?;
            return match entry(m, dict, "ImageType")? {
                Some(Object::Int(3)) => masked(m, dict),
                Some(Object::Int(4)) => coloured(m, dict, Masking::Key(dict)),
                _ => coloured(m, dict, Masking::None),
            };
        }
        let source = m.pop()?;
        begin(m, &[source], Samples::Gray, 1)
    }),
    ("imagemask", |m| {
        if let Object::Dict { .. } = m.operands.peek(0)? {
            let dict = m.pop_dict(Access::ReadOnly)?;
            // Without a word on it, the zeros are painted.
            let decode = numbers_of(m, dict, "Decode")?;
            let painted = decode.first().is_some_and(|v| *v >= 0.5);
            return of_dictionary(m, dict, &Samples::Mask { painted }, 1, Masking::None);
        }
        let source = m.pop()?;
        let matrix = m.pop_matrix()?;
        let painted = m.pop_bool()?;
        let (height, width) = (m.pop_count()?, m.pop_count()?);
        let picture = Picture {
            width,
            height,
            bits: 1,
            samples: Samples::Mask { painted },
            decode: Vec::new(),
            smooth: false,
            mask: None,
            is_jpeg: false,
        };
        start(m, &picture, &matrix, &[source], 1, Order::Whole)
    }),
    ("colorimage", |m| {
        let components = m.pop_count()?;
        let samples = match components {
            1 => Samples::Gray,
            3 => Samples::Rgb,
            4 => Samples::Cmyk,
            _ => return Err(Error::RangeCheck.into()),
        };
        let each = if m.pop_bool()? { components } else { 1 };
        let mut sources = Vec::new();
        for _ in 0..each {
            sources.insert(0, m.pop()?);
        }
        begin(m, &sources, samples, usize::try_from(components).unwrap_or(1))
    }),
];

/// `width height bits matrix`, under what is said of the samples.
fn begin(m: &mut Machine<'_>, sources: &[Object], samples: Samples, components: usize) -> Done {
    let matrix = m.pop_matrix()?;
    let bits = m.pop_count()?;
    let (height, width) = (m.pop_count()?, m.pop_count()?);
    let bits = u8::try_from(bits).map_err(|_e| Error::RangeCheck)?;
    let picture = Picture {
        width,
        height,
        bits,
        samples,
        decode: Vec::new(),
        smooth: false,
        mask: None,
        is_jpeg: false,
    };
    start(m, &picture, &matrix, sources, components, Order::Whole)
}

/// What says which places of an image are left as they were (§4.10.6).
#[derive(Debug, Clone)]
enum Masking {
    None,
    /// `MaskColor` in this dictionary: a colour, or bounds of colours.
    Key(DictId),
    /// Another image, whose rows are here.
    Rows {
        mask: Mask,
        rows: Vec<u8>,
    },
    /// Another image, whose samples come among those of this one.
    Among {
        mask: Mask,
        order: Order,
    },
}

/// In which order the samples of an image and of the one that masks it come.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Order {
    /// These alone.
    Whole,
    /// Those of a mask alone: they are kept until its image comes, the one of this dictionary.
    First { data: DictId, mask: Shown },
    /// Before the samples of each place one that says whether it is painted, as `painted` or not.
    ByPlace { components: usize, painted: bool },
    /// Rows of the mask, so many bytes of them together, and then rows of the image.
    ByRows { before: usize },
}

/// A mask's size, and which of its bits paint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Shown {
    width: u32,
    height: u32,
    painted: bool,
}

impl From<Shown> for Mask {
    fn from(shown: Shown) -> Self {
        let Shown { width, height, painted } = shown;
        Self::Stencil { width, height, painted }
    }
}

/// The most bytes of a mask, which are held until its image is there: one bit for each of 128 million places.
const MAX_MASK: u64 = 16 << 20;

/// An image in the colours of the current space.
fn coloured(m: &mut Machine<'_>, dict: DictId, masking: Masking) -> Done {
    let space = m.graphics.look.space.space.clone();
    if let Space::Tint { inks: 1, other, procedure } = space {
        return table_first(m, dict, *other, procedure, masking);
    }
    of_dictionary(m, dict, &space.samples(), space.components(), masking)
}

/// `ImageType` 3: an image, and another that masks it.
fn masked(m: &mut Machine<'_>, dict: DictId) -> Done {
    let part = |m: &mut Machine<'_>, name: &str| match entry(m, dict, name)? {
        Some(Object::Dict { id, .. }) => Ok(id),
        _ => Err(Error::TypeCheck),
    };
    let (data, other) = (part(m, "DataDict")?, part(m, "MaskDict")?);
    let (width, height) = (integer(m, other, "Width")?, integer(m, other, "Height")?);
    let decode = numbers_of(m, other, "Decode")?;
    let shown = Shown { width, height, painted: decode.first().is_some_and(|v| *v >= 0.5) };
    let mask = Mask::from(shown);
    if mask.length() > MAX_MASK {
        return Err(Error::LimitCheck.into());
    }
    let (columns, rows) = (integer(m, data, "Width")?, integer(m, data, "Height")?);
    match integer(m, dict, "InterleaveType")? {
        1 if (width, height) == (columns, rows) => {
            let components = m.graphics.look.space.space.components();
            let order = Order::ByPlace { components, painted: shown.painted };
            coloured(m, data, Masking::Among { mask, order })
        }
        2 => {
            // One of the two has several rows to each of the other's.
            let of = |many: u32, few: u32| {
                many.checked_div(few).filter(|n| n.checked_mul(few) == Some(many))
            };
            let before = match (of(height, rows), of(rows, height)) {
                (Some(before), _) => before,
                (None, Some(_)) => 1,
                (None, None) => return Err(Error::RangeCheck.into()),
            };
            let row = u64::from(width).div_ceil(8);
            let before = usize::try_from(row.saturating_mul(before.into())).unwrap_or(usize::MAX);
            coloured(m, data, Masking::Among { mask, order: Order::ByRows { before } })
        }
        3 => {
            let samples = Samples::Mask { painted: shown.painted };
            let order = Order::First { data, mask: shown };
            of_dictionary(m, other, &samples, 1, Masking::Among { mask, order })
        }
        _ => Err(Error::RangeCheck.into()),
    }
}

/// The bounds that `MaskColor` in `dict` gives each component, of samples that are written with `bits`.
fn key(m: &mut Machine<'_>, dict: DictId, components: usize, bits: u8) -> Result<Mask, Halt> {
    let numbers = numbers_of(m, dict, "MaskColor")?;
    let pairs: Vec<f64> = if numbers.len() == components {
        numbers.iter().flat_map(|v| [*v, *v]).collect()
    } else if numbers.len() == components.saturating_mul(2) {
        numbers
    } else {
        return Err(Error::RangeCheck.into());
    };
    let of = |value: &f64| {
        let value = crate::number::cut(crate::number::single(*value))
            .and_then(|v| u16::try_from(v).ok())
            .unwrap_or(0);
        // As the samples themselves are widened.
        if bits == 12 { value << 4 | value >> 8 } else { value }
    };
    Ok(Mask::Key(pairs.iter().map(of).collect()))
}

/// An image in one ink: its colours are worked out by the ink's procedure, once for each value a sample can have.
#[derive(Debug)]
pub(crate) struct Inking {
    dict: DictId,
    other: Space,
    procedure: Part,
    masking: Masking,
    /// How many values there are, those that were asked for, and the bytes of their colours.
    count: u32,
    next: u32,
    table: Vec<u8>,
}

impl Inking {
    pub(crate) fn holds(&self) -> Vec<Object> {
        let mut all = vec![Object::dict(self.dict), Object::array(self.procedure)];
        if let Masking::Key(dict) = self.masking {
            all.push(Object::dict(dict));
        }
        all
    }
}

fn table_first(
    m: &mut Machine<'_>,
    dict: DictId,
    other: Space,
    procedure: Part,
    masking: Masking,
) -> Done {
    let bits = match entry(m, dict, "BitsPerComponent")? {
        Some(Object::Int(bits @ 1..=8)) => u32::try_from(bits).unwrap_or(8),
        _ => return Err(Error::RangeCheck.into()),
    };
    let count = 1u32.wrapping_shl(bits);
    let inking = Inking { dict, other, procedure, masking, count, next: 0, table: Vec::new() };
    m.push_frame(Frame::Ink(Box::new(inking)))
}

/// One value further with the table of an ink; and with the last the image begins.
pub(crate) fn ink(m: &mut Machine<'_>, mut inking: Box<Inking>) -> Done {
    let components = inking.other.components();
    if inking.next > 0 {
        let mut values = vec![0.0; components];
        for slot in values.iter_mut().rev() {
            *slot = m.pop_number()?;
        }
        let byte = super::transfer::byte;
        match inking.other.colour(&values) {
            Colour::Gray(v) => inking.table.push(byte(v)),
            Colour::Rgb(v) => inking.table.extend(v.map(byte)),
            Colour::Cmyk(v) => inking.table.extend(v.map(byte)),
            Colour::Pattern { .. } => inking.table.push(0),
        }
    }
    if inking.next >= inking.count {
        let each =
            inking.table.len().checked_div(usize::try_from(inking.count).unwrap_or(1)).unwrap_or(1);
        let components = u8::try_from(each).unwrap_or(1);
        let samples = Samples::Indexed { components, table: inking.table };
        return of_dictionary(m, inking.dict, &samples, 1, inking.masking);
    }
    let last = inking.count.saturating_sub(1).max(1);
    let value = f64::from(inking.next) / f64::from(last);
    // A sample stands for as much ink as `Decode` says.
    let decode = numbers_of(m, inking.dict, "Decode")?;
    let value = match *decode.as_slice() {
        [from, to] => from + (to - from) * value,
        _ => value,
    };
    let procedure = inking.procedure;
    inking.next = inking.next.saturating_add(1);
    m.push_frame(Frame::Ink(inking))?;
    m.push_real(value)?;
    m.enter(procedure)
}

fn integer(m: &mut Machine<'_>, dict: DictId, name: &str) -> Result<u32, Error> {
    match entry(m, dict, name)? {
        Some(Object::Int(v)) => u32::try_from(v).map_err(|_e| Error::RangeCheck),
        _ => Err(Error::TypeCheck),
    }
}

fn of_dictionary(
    m: &mut Machine<'_>,
    dict: DictId,
    samples: &Samples,
    components: usize,
    masking: Masking,
) -> Done {
    let (width, height) = (integer(m, dict, "Width")?, integer(m, dict, "Height")?);
    let is_mask = matches!(samples, Samples::Mask { .. });
    let bits = if is_mask { 1 } else { integer(m, dict, "BitsPerComponent")? };
    let bits = u8::try_from(bits).map_err(|_e| Error::RangeCheck)?;
    let matrix = entry(m, dict, "ImageMatrix")?.ok_or(Error::Undefined)?;
    m.push(matrix)?;
    let matrix = m.pop_matrix()?;
    let source = entry(m, dict, "DataSource")?.ok_or(Error::Undefined)?;
    let sources = match source {
        Object::Array { part, exec: false, .. } => {
            // One more than fits is enough to see that there are too many.
            let most = u32::try_from(components.saturating_add(1)).unwrap_or(u32::MAX);
            m.memory.items(part.head(most)).to_vec()
        }
        _ => vec![source],
    };
    if sources.len() != 1 && sources.len() != components {
        return Err(Error::RangeCheck.into());
    }
    let mut decode = if is_mask { Vec::new() } else { numbers_of(m, dict, "Decode")? };
    if !decode.is_empty() && decode.len() != components.saturating_mul(2) {
        return Err(Error::RangeCheck.into());
    }
    // A table of inks has it in it already.
    if m.graphics.look.space.space.is_ink() {
        decode.clear();
    }
    let usual = if matches!(samples, Samples::Indexed { .. }) {
        f64::from(1u32.wrapping_shl(bits.into()).wrapping_sub(1))
    } else {
        1.0
    };
    let is_usual = |pair: &[f64]| pair.first() == Some(&0.0) && pair.get(1) == Some(&usual);
    if decode.chunks(2).all(is_usual) {
        decode.clear();
    }
    let smooth = matches!(entry(m, dict, "Interpolate")?, Some(Object::Bool(true)));
    let (mask, order, rows) = match masking {
        Masking::None => (None, Order::Whole, Vec::new()),
        Masking::Key(dict) => (Some(key(m, dict, components, bits)?), Order::Whole, Vec::new()),
        Masking::Rows { mask, rows } => (Some(mask), Order::Whole, rows),
        Masking::Among { mask, order } => {
            if sources.len() != 1 {
                return Err(Error::RangeCheck.into());
            }
            ((!is_mask).then_some(mask), order, Vec::new())
        }
    };
    let samples = samples.clone();
    let picture = Picture { width, height, bits, samples, decode, smooth, mask, is_jpeg: false };
    start(m, &picture, &matrix, &sources, components, order)?;
    m.graphics.page.mask(&rows);
    Ok(())
}

/// The numbers of the array called `name` in `dict`; none if there is none.
fn numbers_of(m: &mut Machine<'_>, dict: DictId, name: &str) -> Result<Vec<f64>, Halt> {
    match entry(m, dict, name)? {
        Some(list @ Object::Array { .. }) => super::userpath::numbers(m, list),
        _ => Ok(Vec::new()),
    }
}

/// Where samples come from, and those that came and are not used yet.
#[derive(Debug)]
enum Source {
    File(FileId),
    /// What came of it, and how much of that is used.
    Procedure {
        body: Part,
        came: Vec<u8>,
        at: usize,
        ended: bool,
    },
}

/// An image whose samples are coming.
#[derive(Debug)]
pub(crate) struct Imaging {
    sources: Vec<Source>,
    /// Bytes of one row from each source, and rows that are left.
    row: usize,
    rows: u32,
    /// Where one source has all, the bytes that are left of them.
    left: u64,
    /// Bits of a sample as they come.
    bits: u8,
    width: u32,
    order: Order,
    /// Rows of a mask that comes before its image.
    kept: Vec<u8>,
    /// What becomes of the samples, how many a colour has, and which of them the next is.
    curves: Option<(Rc<Curves>, usize, usize)>,
    /// The source whose procedure is running.
    asked: Option<usize>,
    held: Held,
}

impl Imaging {
    /// Notes how much is held here.
    fn note(&mut self) -> Result<(), Error> {
        let came = |source: &Source| match source {
            Source::Procedure { came, .. } => came.len(),
            Source::File(_) => 0,
        };
        let all = self.sources.iter().map(came).fold(self.kept.len(), usize::saturating_add);
        self.held.set(all)
    }

    /// Has the transfer functions change `samples`.
    fn bend(&mut self, samples: &mut [u8]) {
        if let Some((curves, components, at)) = &mut self.curves {
            *at = curves.bytes(*components, *at, samples);
        }
    }

    /// The procedures it still has to run.
    pub(crate) fn holds(&self) -> Vec<Object> {
        let body = |source: &Source| match source {
            Source::Procedure { body, .. } => Some(Object::array(*body)),
            Source::File(_) => None,
        };
        let data = match self.order {
            Order::First { data, .. } => Some(Object::dict(data)),
            Order::Whole | Order::ByPlace { .. } | Order::ByRows { .. } => None,
        };
        self.sources.iter().filter_map(body).chain(data).collect()
    }
}

fn start(
    m: &mut Machine<'_>,
    picture: &Picture,
    matrix: &Transform,
    sources: &[Object],
    components: usize,
    order: Order,
) -> Done {
    /// The most bytes of a row: more than any image has, and few enough to be held for each component.
    const MAX_ROW: u64 = 4 << 20;
    if !matches!(picture.bits, 1 | 2 | 4 | 8 | 12) {
        return Err(Error::RangeCheck.into());
    }
    let back = matrix.invert().ok_or(Error::UndefinedResult)?;
    let mut all = Vec::new();
    for source in sources {
        all.push(match *source {
            Object::File { id, .. } => Source::File(id),
            Object::String { part, .. } => {
                let bytes = m.memory.bytes(part).to_vec();
                m.charge(u64::from(part.len()) / 4)?;
                Source::File(m.files.of_bytes(bytes)?)
            }
            Object::Array { part, exec: true, .. } => {
                Source::Procedure { body: part, came: Vec::new(), at: 0, ended: false }
            }
            _ => return Err(Error::TypeCheck.into()),
        });
    }
    // Rows as they come: each source's are whole bytes.
    let each = if sources.len() == 1 { components } else { 1 };
    let each = if matches!(order, Order::ByPlace { .. }) { each.saturating_add(1) } else { each };
    let bits = u64::from(picture.bits).saturating_mul(u64::try_from(each).unwrap_or(1));
    let mut row = u64::from(picture.width).saturating_mul(bits).div_ceil(8);
    let mut rows = picture.height;
    if let (Order::ByRows { before }, Some(Mask::Stencil { height, .. })) = (order, &picture.mask) {
        // Of each together as many as make one of the other: a piece that is read like a row.
        let pieces = rows.min(*height).max(1);
        let together = u64::from(rows.checked_div(pieces).unwrap_or(1));
        if picture.bits == 12 && together > 1 {
            // Half a byte may stand between them: nobody writes that.
            return Err(Error::RangeCheck.into());
        }
        row =
            row.saturating_mul(together).saturating_add(u64::try_from(before).unwrap_or(u64::MAX));
        rows = pieces;
    }
    if row > MAX_ROW {
        return Err(Error::LimitCheck.into());
    }
    // PDF has no samples of twelve bits: they are written with sixteen.
    // A JPEG file goes on as it is, but into a glyph.
    let mut is_jpeg = false;
    if let [Source::File(id)] = *all.as_slice()
        && !m.graphics.page.is_in_glyph()
        && m.graphics.look.curves.is_none()
        && order == Order::Whole
    {
        is_jpeg = m.files.pass_on_jpeg(id);
    }
    if let Samples::Indexed { table, .. } = &picture.samples {
        // It is written in digits.
        m.charge(u64::try_from(table.len()).unwrap_or(u64::MAX).saturating_mul(32))?;
    }
    let bits = if picture.bits == 12 { 16 } else { picture.bits };
    let mut written = Picture { bits, is_jpeg, ..picture.clone() };
    let mut curves = None;
    // A colour that is masked out is known by its samples as they are.
    if let Some(all) =
        m.graphics.look.curves.as_ref().filter(|_| !matches!(picture.mask, Some(Mask::Key(_))))
    {
        match (&mut written.samples, bits) {
            (Samples::Indexed { components, table }, _) => {
                all.bytes(usize::from(*components), 0, table);
            }
            (samples @ Samples::Gray, 1..=8) => {
                *samples = all.table(bits, &picture.decode);
                written.decode.clear();
            }
            // A mask has the colour's curve. Colours that say something else than usual, or have other than eight bits, are seldom: they stay.
            (Samples::Rgb | Samples::Cmyk, 8) if picture.decode.is_empty() => {
                curves = Some((Rc::clone(all), components, 0));
            }
            _ => {}
        }
    }
    // The first row lies at the top of the unit square that PDF puts an image in.
    let unit = Transform::new(
        picture.width.into(),
        0.0,
        0.0,
        -f64::from(picture.height),
        0.0,
        picture.height.into(),
    );
    let to = unit.then(&back).then(&m.graphics.look.matrix);
    super::paint::pay_for_clip(m)?;
    let is_kept = matches!(order, Order::First { .. });
    if !is_kept && !m.graphics.begin_image(&written, &to) {
        return Err(Halt::End(End::PageFull));
    }
    let imaging = Imaging {
        sources: all,
        row: usize::try_from(row).unwrap_or(0),
        rows: if row == 0 { 0 } else { rows },
        left: if is_jpeg { u64::MAX } else { row.saturating_mul(rows.into()) },
        bits: picture.bits,
        width: picture.width,
        order,
        kept: Vec::new(),
        curves,
        asked: None,
        held: m.shelf.share(),
    };
    m.push_frame(Frame::Image(Box::new(imaging)))
}

/// Takes what samples there are, and asks for more.
pub(crate) fn step(m: &mut Machine<'_>, mut imaging: Box<Imaging>) -> Done {
    /// Bytes that go on to the page in one step.
    const PIECE: usize = 1 << 16;
    if let Some(asked) = imaging.asked.take()
        && let Some(Source::Procedure { came, at, ended, .. }) = imaging.sources.get_mut(asked)
    {
        let Object::String { part, .. } = m.pop()? else { return Err(Error::TypeCheck.into()) };
        m.charge(u64::from(part.len()) / 4)?;
        let used = std::mem::take(at).min(came.len());
        came.drain(..used);
        came.extend_from_slice(m.memory.bytes(part));
        *ended = part.is_empty();
        imaging.note()?;
    }
    if imaging.rows == 0 || imaging.left == 0 {
        return through(m, *imaging);
    }
    let is_whole = matches!(imaging.order, Order::Whole | Order::First { .. });
    let is_plain = imaging.sources.len() == 1 && imaging.bits != 12 && is_whole;
    let row = imaging.row;
    let needed =
        if is_plain { usize::try_from(imaging.left).unwrap_or(usize::MAX).min(PIECE) } else { row };
    let mut parts: Vec<Vec<u8>> = Vec::new();
    // First each source is seen to have a row, or the end; only then is anything taken.
    for number in 0..imaging.sources.len() {
        let least = if is_plain { 1 } else { row };
        match ready(m, &imaging, number, least) {
            Ok(()) => {}
            Err(Wait::Procedure(body)) => {
                imaging.asked = Some(number);
                m.push_frame(Frame::Image(imaging))?;
                return m.enter(body);
            }
            Err(Wait::Halt(Halt::Ask(file, procedure))) => {
                m.push_frame(Frame::Image(imaging))?;
                return Err(Halt::Ask(file, procedure));
            }
            Err(Wait::Halt(why)) => return Err(why),
        }
    }
    for source in &mut imaging.sources {
        parts.push(take(m, source, needed)?);
    }
    if parts.iter().any(Vec::is_empty) {
        // The data has come to its end before the image has.
        return through(m, *imaging);
    }
    if is_plain {
        let mut samples = parts.into_iter().next().unwrap_or_default();
        imaging.bend(&mut samples);
        imaging.left =
            imaging.left.saturating_sub(u64::try_from(samples.len()).unwrap_or(u64::MAX));
        m.charge(u64::try_from(samples.len()).unwrap_or(u64::MAX) / 2)?;
        if let Order::First { .. } = imaging.order {
            imaging.kept.extend_from_slice(&samples);
            imaging.note()?;
        } else {
            m.graphics.page.samples(&samples);
        }
    } else {
        let bytes = parts.len().saturating_mul(row);
        m.charge(u64::try_from(bytes).unwrap_or(u64::MAX).saturating_mul(16))?;
        let mask = split(&mut parts, &imaging);
        m.graphics.page.mask(&mask);
        let row = parts.first().map_or(0, Vec::len);
        let mut samples = woven(&parts, imaging.bits, imaging.width, row);
        imaging.bend(&mut samples);
        m.graphics.page.samples(&samples);
        imaging.rows = imaging.rows.saturating_sub(1);
    }
    m.push_frame(Frame::Image(imaging))
}

/// All samples have come, or no more do. After a mask that came first its image does.
fn through(m: &mut Machine<'_>, imaging: Imaging) -> Done {
    let Order::First { data, mask } = imaging.order else {
        m.graphics.page.end_image();
        return Ok(());
    };
    coloured(m, data, Masking::Rows { mask: mask.into(), rows: imaging.kept })
}

/// Takes the mask out of a row, or a piece, in which both come: its rows are left, and the image's.
fn split(parts: &mut [Vec<u8>], imaging: &Imaging) -> Vec<u8> {
    let Some(part) = parts.first_mut() else { return Vec::new() };
    match imaging.order {
        Order::Whole | Order::First { .. } => Vec::new(),
        Order::ByRows { before } => {
            let image = part.split_off(before.min(part.len()));
            std::mem::replace(part, image)
        }
        Order::ByPlace { components, painted } => {
            let bits = usize::from(imaging.bits);
            let (mut mask, mut image) = (Packed::default(), Packed::default());
            let width = usize::try_from(imaging.width).unwrap_or(0);
            let mut at = 0usize;
            // A place that never came is not painted.
            let there = part.len().saturating_mul(8).checked_div(bits).unwrap_or(0);
            for _ in 0..width {
                let is_there = at < there;
                let bit =
                    if is_there { sample(part, at, bits).min(1) } else { u32::from(!painted) };
                mask.push(bit, 1);
                at = at.saturating_add(1);
                for _ in 0..components {
                    image.push(sample(part, at, bits), imaging.bits);
                    at = at.saturating_add(1);
                }
            }
            *part = image.finished();
            mask.finished()
        }
    }
}

/// Sample `n` of those of `bits` in `part`.
fn sample(part: &[u8], n: usize, bits: usize) -> u32 {
    let at = n.saturating_mul(bits);
    // Two bytes hold any sample, wherever in the first it begins.
    let byte = |i: usize| u32::from(part.get((at / 8).saturating_add(i)).copied().unwrap_or(0));
    let pair = byte(0) << 8 | byte(1);
    let shift = u32::try_from(16usize.saturating_sub(at % 8).saturating_sub(bits)).unwrap_or(0);
    pair.wrapping_shr(shift) & 1u32.wrapping_shl(u32::try_from(bits).unwrap_or(0)).wrapping_sub(1)
}

/// Samples of up to twelve bits one after the other, in whole bytes at the end.
#[derive(Debug, Default)]
struct Packed {
    out: Vec<u8>,
    held: u32,
    count: u32,
}

impl Packed {
    fn push(&mut self, value: u32, bits: u8) {
        self.held = self.held.wrapping_shl(bits.into()) | value;
        self.count = self.count.saturating_add(bits.into());
        while self.count >= 8 {
            self.count = self.count.saturating_sub(8);
            self.out.push(u8::try_from(self.held.wrapping_shr(self.count) & 0xFF).unwrap_or(0));
        }
    }

    fn finished(mut self) -> Vec<u8> {
        if self.count > 0 {
            let left = 8u32.saturating_sub(self.count);
            self.out.push(u8::try_from(self.held.wrapping_shl(left) & 0xFF).unwrap_or(0));
        }
        self.out
    }
}

/// What has to be waited for before a source can be read.
enum Wait {
    Procedure(Part),
    Halt(Halt),
}

/// Sees to it that source `number` has `least` bytes, or is at its end.
fn ready(m: &mut Machine<'_>, imaging: &Imaging, number: usize, least: usize) -> Result<(), Wait> {
    match imaging.sources.get(number) {
        Some(Source::Procedure { body, came, at, ended })
            if came.len().saturating_sub(*at) < least && !ended =>
        {
            Err(Wait::Procedure(*body))
        }
        Some(Source::File(id)) => {
            while m.files.window(*id).len() < least {
                match m.files.more(*id).map_err(|why| Wait::Halt(why.into()))? {
                    More::Some => {}
                    More::None => break,
                    More::Ask(file, procedure) => {
                        return Err(Wait::Halt(Halt::Ask(file, procedure)));
                    }
                }
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

/// Up to `count` bytes of `source`.
fn take(m: &mut Machine<'_>, source: &mut Source, count: usize) -> Result<Vec<u8>, Error> {
    match source {
        Source::File(id) => {
            let window = m.files.window(*id);
            let bytes = window.get(..count).unwrap_or(window).to_vec();
            m.files.consume(*id, bytes.len());
            m.files.settle(*id)?;
            Ok(bytes)
        }
        Source::Procedure { came, at, .. } => {
            let end = at.saturating_add(count).min(came.len());
            let bytes = came.get(*at..end).unwrap_or_default().to_vec();
            *at = end;
            Ok(bytes)
        }
    }
}

/// One row of samples as PDF has them: a sample of each source in turn, and those of twelve bits with sixteen.
fn woven(parts: &[Vec<u8>], bits: u8, width: u32, row: usize) -> Vec<u8> {
    let size = usize::from(bits);
    let each = if parts.len() == 1 {
        // As many as the row has, of whatever components.
        row.saturating_mul(8).checked_div(size).unwrap_or(0)
    } else {
        usize::try_from(width).unwrap_or(0)
    };
    let mut out = Packed::default();
    for n in 0..each {
        for part in parts {
            let value = sample(part, n, size);
            if bits == 12 {
                // The highest four bits once more, so that the greatest stays the greatest.
                out.push(value << 4 | value >> 8, 16);
            } else {
                out.push(value, bits);
            }
        }
    }
    out.finished()
}
