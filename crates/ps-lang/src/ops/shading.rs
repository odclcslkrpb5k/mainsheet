//! Shadings (§4.9.3, §8.1): what a program says of one is said again in the words of PDF, which has them from here:
//! dictionary for dictionary, with the functions in them (§3.10) and the data of meshes.

use mainsheet_ps_page::{Described, Piece};

use super::colour::MAX_INKS;
use super::font::entry;
use super::userpath::numbers;
use crate::error::Error;
use crate::files::More;
use crate::machine::{Done, Halt, Machine};
use crate::object::{Access, DictId, FileId, Object, Part};

/// The group, as the table in `ops.rs` has it.
pub(super) const OPERATORS: super::Group = &[("shfill", |m| {
    let dict = m.pop_dict(Access::ReadOnly)?;
    let shading = shading(m, dict)?;
    super::paint::pay_for_clip(m)?;
    m.graphics.fill_shading(&shading);
    super::paint::found_room(m)
})];

/// The most bytes that a shading may have, all functions in it together, while it is put into words.
const MAX_DATA: usize = 32 << 20;

/// What a number counts for in that: it is held as one, among others of its corner, and written.
const NUMBER: usize = 48;

/// What is left of [`MAX_DATA`].
struct Room(usize);

impl Room {
    fn take(&mut self, bytes: usize) -> Result<(), Error> {
        self.0 = self.0.checked_sub(bytes).ok_or(Error::LimitCheck)?;
        Ok(())
    }
}

/// Functions within functions.
const MAX_DEPTH: u32 = 4;

/// A dictionary being written.
#[derive(Default)]
struct Words {
    pieces: Vec<Piece>,
    text: Vec<u8>,
}

impl Words {
    fn say(&mut self, text: &str) {
        self.text.extend_from_slice(text.as_bytes());
        self.text.push(b' ');
    }

    fn number(&mut self, value: f64) {
        // Plain, and as fine as a program's own numbers are.
        let text = format!("{value:.9}");
        let short = if text.contains('.') {
            text.trim_end_matches('0').trim_end_matches('.')
        } else {
            &text
        };
        self.say(if short == "-0" { "0" } else { short });
    }

    fn list(&mut self, key: &str, values: &[f64]) {
        self.say(&format!("/{key} ["));
        for value in values {
            self.number(*value);
        }
        self.say("]");
    }

    fn object(&mut self, object: Described) {
        self.pieces.push(Piece::Text(std::mem::take(&mut self.text)));
        self.pieces.push(Piece::Object(Box::new(object)));
        self.say("");
    }

    fn done(mut self, data: Option<Vec<u8>>) -> Described {
        self.pieces.push(Piece::Text(self.text));
        Described { pieces: self.pieces, data }
    }
}

/// The numbers of the array `key` of `dict`; `None` if there is none.
fn list(
    m: &mut Machine<'_>,
    room: &mut Room,
    dict: DictId,
    key: &str,
) -> Result<Option<Vec<f64>>, Halt> {
    match entry(m, dict, key)? {
        Some(array @ Object::Array { part, .. }) => {
            take_numbers(m, room, part)?;
            numbers(m, array).map(Some)
        }
        Some(Object::Null) | None => Ok(None),
        Some(_) => Err(Error::TypeCheck.into()),
    }
}

/// Room for the numbers of `part`, and the work of writing them.
fn take_numbers(m: &mut Machine<'_>, room: &mut Room, part: Part) -> Done {
    let count = usize::try_from(part.len()).unwrap_or(usize::MAX);
    room.take(count.saturating_mul(NUMBER))?;
    m.charge(u64::from(part.len()).saturating_mul(256))
}

/// The same, which has to be there.
fn needed(m: &mut Machine<'_>, room: &mut Room, dict: DictId, key: &str) -> Result<Vec<f64>, Halt> {
    Ok(list(m, room, dict, key)?.ok_or(Error::Undefined)?)
}

fn integer(m: &mut Machine<'_>, dict: DictId, key: &str) -> Result<i32, Error> {
    match entry(m, dict, key)? {
        Some(Object::Int(v)) => Ok(v),
        Some(_) => Err(Error::TypeCheck),
        None => Err(Error::Undefined),
    }
}

/// The shading that `dict` says.
pub(super) fn shading(m: &mut Machine<'_>, dict: DictId) -> Result<Described, Halt> {
    let room = &mut Room(MAX_DATA);
    let mut out = Words::default();
    let kind = integer(m, dict, "ShadingType")?;
    out.say(&format!("/ShadingType {kind}"));
    let space = entry(m, dict, "ColorSpace")?.ok_or(Error::Undefined)?;
    out.say("/ColorSpace");
    let components = colour_space(m, &mut out, space, 0)?;
    for key in ["Background", "BBox", "Coords", "Domain", "Matrix"] {
        if let Some(values) = list(m, room, dict, key)? {
            out.list(key, &values);
        }
    }
    if let Some(Object::Array { part, .. }) = entry(m, dict, "Extend")? {
        let is = |object: Option<Object>| object == Some(Object::Bool(true));
        let (from, to) = (is(m.memory.item(part, 0)), is(m.memory.item(part, 1)));
        out.say(&format!("/Extend [{from} {to}]"));
    }
    let has_function = match entry(m, dict, "Function")? {
        Some(Object::Dict { id, .. }) => {
            out.say("/Function");
            let function = function(m, room, id, 0)?;
            out.object(function);
            true
        }
        Some(Object::Array { part, .. }) => {
            out.say("/Function [");
            functions(m, room, &mut out, part, 0)?;
            out.say("]");
            true
        }
        _ => false,
    };
    match kind {
        1..=3 => {
            if !has_function {
                return Err(Error::Undefined.into());
            }
            if kind != 1 {
                needed(m, room, dict, "Coords")?;
            }
            Ok(out.done(None))
        }
        4..=7 => {
            let each = if has_function { 1 } else { components };
            let data = mesh(m, room, &mut out, dict, kind, each)?;
            Ok(out.done(Some(data)))
        }
        _ => Err(Error::RangeCheck.into()),
    }
}

fn functions(
    m: &mut Machine<'_>,
    room: &mut Room,
    out: &mut Words,
    part: Part,
    depth: u32,
) -> Done {
    for object in m.memory.items(part.head(32)).to_vec() {
        let Object::Dict { id, .. } = object else { return Err(Error::TypeCheck.into()) };
        let function = function(m, room, id, depth)?;
        out.object(function);
    }
    Ok(())
}

/// A function: from samples, a power, or others put side by side.
fn function(
    m: &mut Machine<'_>,
    room: &mut Room,
    dict: DictId,
    depth: u32,
) -> Result<Described, Halt> {
    if depth > MAX_DEPTH {
        return Err(Error::LimitCheck.into());
    }
    m.charge(1024)?;
    let mut out = Words::default();
    let kind = integer(m, dict, "FunctionType")?;
    out.say(&format!("/FunctionType {kind}"));
    let domain = needed(m, room, dict, "Domain")?;
    out.list("Domain", &domain);
    if let Some(range) = list(m, room, dict, "Range")? {
        out.list("Range", &range);
    }
    match kind {
        0 => {
            let size = needed(m, room, dict, "Size")?;
            out.list("Size", &size);
            let bits = integer(m, dict, "BitsPerSample")?;
            out.say(&format!("/BitsPerSample {bits}"));
            for key in ["Encode", "Decode"] {
                if let Some(values) = list(m, room, dict, key)? {
                    out.list(key, &values);
                }
            }
            let source = entry(m, dict, "DataSource")?.ok_or(Error::Undefined)?;
            let data = data(m, room, source)?;
            Ok(out.done(Some(data)))
        }
        2 => {
            for key in ["C0", "C1"] {
                if let Some(values) = list(m, room, dict, key)? {
                    out.list(key, &values);
                }
            }
            let power = entry(m, dict, "N")?.and_then(Object::number).ok_or(Error::TypeCheck)?;
            out.say("/N");
            out.number(power.into());
            Ok(out.done(None))
        }
        3 => {
            for key in ["Bounds", "Encode"] {
                let values = needed(m, room, dict, key)?;
                out.list(key, &values);
            }
            let Some(Object::Array { part, .. }) = entry(m, dict, "Functions")? else {
                return Err(Error::TypeCheck.into());
            };
            out.say("/Functions [");
            functions(m, room, &mut out, part, depth.saturating_add(1))?;
            out.say("]");
            Ok(out.done(None))
        }
        _ => Err(Error::RangeCheck.into()),
    }
}

/// Writes the colour space `object`, and says how many components it has.
fn colour_space(
    m: &mut Machine<'_>,
    out: &mut Words,
    object: Object,
    depth: u32,
) -> Result<usize, Halt> {
    let items = match object {
        Object::Name { .. } => vec![object],
        Object::Array { part, .. } => m.memory.items(part.head(5)).to_vec(),
        _ => return Err(Error::TypeCheck.into()),
    };
    let Some(Object::Name { id, .. }) = items.first().copied() else {
        return Err(Error::TypeCheck.into());
    };
    let (name, count) = match m.memory.name_text(id) {
        b"DeviceGray" | b"CIEBasedA" => ("/DeviceGray", 1),
        b"DeviceRGB" | b"CIEBasedABC" | b"CIEBasedDEF" => ("/DeviceRGB", 3),
        b"DeviceCMYK" | b"CIEBasedDEFG" => ("/DeviceCMYK", 4),
        b"Separation" | b"DeviceN" if depth == 0 => {
            let [_, names, other, Object::Array { part: procedure, .. }, ..] = *items.as_slice()
            else {
                return Err(Error::TypeCheck.into());
            };
            let inks = if let Object::Array { part, .. } = names {
                usize::try_from(part.len()).unwrap_or(1)
            } else {
                1
            };
            if inks > MAX_INKS {
                return Err(Error::LimitCheck.into());
            }
            // Their names say nothing on a screen: any will do that are not alike.
            out.say("[/DeviceN [");
            (0..inks).for_each(|n| out.say(&format!("/Ink{n}")));
            out.say("]");
            let components = colour_space(m, out, other, 1)?;
            let mut text = String::new();
            calculator(m, procedure, &mut text, 0)?;
            let mut tint = Words::default();
            tint.say("/FunctionType 4");
            tint.list("Domain", &[0.0, 1.0].repeat(inks));
            tint.list("Range", &[0.0, 1.0].repeat(components));
            out.object(tint.done(Some(text.into_bytes())));
            out.say("]");
            return Ok(inks);
        }
        _ => return Err(Error::RangeCheck.into()),
    };
    out.say(name);
    Ok(count)
}

/// The operators that a calculator of PDF has (ISO 32000-2 §7.10.5).
const CALCULATES: [&str; 42] = [
    "abs", "add", "atan", "ceiling", "cos", "cvi", "cvr", "div", "exp", "floor", "idiv", "ln",
    "log", "mod", "mul", "neg", "round", "sin", "sqrt", "sub", "truncate", "and", "bitshift", "eq",
    "false", "ge", "gt", "le", "lt", "ne", "not", "or", "true", "xor", "if", "ifelse", "copy",
    "dup", "exch", "index", "pop", "roll",
];

/// Writes a procedure that is nothing but arithmetic; any other is none that PDF could run.
fn calculator(m: &mut Machine<'_>, procedure: Part, out: &mut String, depth: u32) -> Done {
    if depth > 16 || out.len() > MAX_DATA {
        return Err(Error::LimitCheck.into());
    }
    m.charge(u64::from(procedure.len()).saturating_mul(16))?;
    out.push_str("{ ");
    for object in m.memory.items(procedure).to_vec() {
        // A name is what it stands for now, if that is an operator or a number.
        let object = match object {
            Object::Name { id, exec: true } => m.look_up(id).ok_or(Error::Undefined)?,
            other => other,
        };
        match object {
            Object::Operator(op) if CALCULATES.contains(&super::name_of(op)) => {
                out.push_str(super::name_of(op));
            }
            Object::Array { part, exec: true, .. } => {
                calculator(m, part, out, depth.saturating_add(1))?;
            }
            Object::Bool(v) => out.push_str(if v { "true" } else { "false" }),
            Object::Int(v) => out.push_str(&v.to_string()),
            Object::Real(v) => out.push_str(&plain(v)),
            _ => return Err(Error::RangeCheck.into()),
        }
        out.push(' ');
    }
    out.push_str("} ");
    Ok(())
}

/// All bytes of a string or a file.
fn data(m: &mut Machine<'_>, room: &mut Room, source: Object) -> Result<Vec<u8>, Halt> {
    match source {
        Object::String { part, .. } => {
            room.take(usize::try_from(part.len()).unwrap_or(usize::MAX))?;
            m.charge(u64::from(part.len()))?;
            Ok(m.memory.bytes(part).to_vec())
        }
        Object::File { id, .. } => whole(m, room, id),
        _ => Err(Error::TypeCheck.into()),
    }
}

fn whole(m: &mut Machine<'_>, room: &mut Room, id: FileId) -> Result<Vec<u8>, Halt> {
    let mut all = Vec::new();
    loop {
        let window = m.files.window(id).to_vec();
        m.charge(u64::try_from(window.len()).unwrap_or(u64::MAX))?;
        m.files.consume(id, window.len());
        room.take(window.len())?;
        all.extend(window);
        match m.files.more(id)? {
            More::Some => {}
            More::None => return Ok(all),
            // A procedure cannot be run in the middle of this.
            More::Ask(..) => return Err(Error::RangeCheck.into()),
        }
    }
}

/// The data of a mesh, and what it says of it; `each` is how many numbers a colour has.
fn mesh(
    m: &mut Machine<'_>,
    room: &mut Room,
    out: &mut Words,
    dict: DictId,
    kind: i32,
    each: usize,
) -> Result<Vec<u8>, Halt> {
    if kind == 5 {
        let row = integer(m, dict, "VerticesPerRow")?;
        out.say(&format!("/VerticesPerRow {row}"));
    }
    let source = entry(m, dict, "DataSource")?.ok_or(Error::Undefined)?;
    if let Object::Array { part, .. } = source {
        take_numbers(m, room, part)?;
        let values = numbers(m, source)?;
        return packed(out, &values, kind, each);
    }
    for key in ["BitsPerCoordinate", "BitsPerComponent"] {
        let bits = integer(m, dict, key)?;
        out.say(&format!("/{key} {bits}"));
    }
    if kind != 5 {
        let bits = integer(m, dict, "BitsPerFlag")?;
        out.say(&format!("/BitsPerFlag {bits}"));
    }
    let decode = needed(m, room, dict, "Decode")?;
    out.list("Decode", &decode);
    data(m, room, source)
}

/// A corner or a patch: its flag, its places and its colours.
type Group = (Option<u8>, Vec<f64>, Vec<f64>);

/// A mesh that is a list of numbers, as PDF has it, which knows only bits: places in 32 and colours in 16.
fn packed(out: &mut Words, values: &[f64], kind: i32, each: usize) -> Result<Vec<u8>, Halt> {
    let mut groups: Vec<Group> = Vec::new();
    let mut rest = values;
    while !rest.is_empty() {
        let mut flag = None;
        if kind != 5 {
            let (first, after) = rest.split_first().ok_or(Error::RangeCheck)?;
            flag = Some((0..=3u8).find(|f| f64::from(*f) >= *first).ok_or(Error::RangeCheck)?);
            rest = after;
        }
        // A patch that goes on from another has four points and two colours fewer.
        let (points, colours) = match (kind, flag) {
            (6, Some(0)) => (12, 4),
            (6, _) => (8, 2),
            (7, Some(0)) => (16, 4),
            (7, _) => (12, 2),
            _ => (1, 1),
        };
        let (places, after) =
            rest.split_at_checked(usize::saturating_mul(points, 2)).ok_or(Error::RangeCheck)?;
        let (shades, after) =
            after.split_at_checked(each.saturating_mul(colours)).ok_or(Error::RangeCheck)?;
        groups.push((flag, places.to_vec(), shades.to_vec()));
        rest = after;
    }
    let bounds = |of: fn(&Group) -> &Vec<f64>| {
        let (low, high) = groups
            .iter()
            .flat_map(of)
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), v| (a.min(*v), b.max(*v)));
        if low < high { (low, high) } else { (low.min(0.0), low.max(0.0) + 1.0) }
    };
    let (from, to) = bounds(|g| &g.1);
    let (dark, light) = bounds(|g| &g.2);
    out.say("/BitsPerCoordinate 32 /BitsPerComponent 16");
    if kind != 5 {
        out.say("/BitsPerFlag 8");
    }
    let mut decode = vec![from, to, from, to];
    decode.extend([dark, light].repeat(each));
    out.list("Decode", &decode);
    let part =
        |v: f64, (low, high): (f64, f64), most: f64| ((v - low) / (high - low) * most).round();
    let mut data = Vec::new();
    for (flag, places, shades) in &groups {
        data.extend(flag);
        for v in places {
            data.extend_from_slice(
                &whole_number(part(*v, (from, to), f64::from(u32::MAX))).to_be_bytes(),
            );
        }
        for v in shades {
            let shade = whole_number(part(*v, (dark, light), f64::from(u16::MAX)));
            data.extend_from_slice(&u16::try_from(shade).unwrap_or(u16::MAX).to_be_bytes());
        }
    }
    Ok(data)
}

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "float-to-int `as` saturates and maps NaN to 0, which is the intent"
)]
fn whole_number(v: f64) -> u32 {
    v as u32
}

/// A real as PDF writes one, never with an exponent.
fn plain(v: f32) -> String {
    format!("{v:.7}")
}
