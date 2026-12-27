//! The operators, in groups as the reference has them. This table is all there is (docs/plan-postscript.md §3): a name
//! that is not in it, and that the program has not defined, is `undefined`. `docs/postscript-operators.tsv` says what
//! each is here, and `tests/table.rs` holds the two together.
#![expect(
    clippy::wildcard_enum_match_arm,
    reason = "an operator takes one or two of the kinds of objects; every other is a typecheck"
)]

mod arithmetic;
mod cid;
mod cmap;
pub(crate) mod colour;
mod compare;
pub(crate) mod composite;
mod control;
mod convert;
mod data;
mod device;
mod file;
mod font;
mod fontset;
mod glyph;
mod gstate;
pub(crate) mod image;
mod matrix;
mod paint;
mod parameters;
pub(crate) mod path;
mod resource;
mod shading;
pub(crate) mod show;
mod stack;
pub(crate) mod transfer;
mod userpath;

use crate::error::Error;
use crate::machine::{Done, Halt, Machine};
use crate::memory::Memory;
use crate::object::{Access, DictId, FileId, NameId, Object, OpId, Part};

/// What an operator does.
pub(crate) type Act = for<'m, 'd> fn(&'m mut Machine<'d>) -> Done;

/// A group of operators.
type Group = &'static [(&'static str, Act)];

const GROUPS: [Group; 23] = [
    stack::OPERATORS,
    arithmetic::OPERATORS,
    compare::OPERATORS,
    control::OPERATORS,
    convert::OPERATORS,
    data::OPERATORS,
    file::OPERATORS,
    parameters::OPERATORS,
    resource::OPERATORS,
    matrix::OPERATORS,
    gstate::OPERATORS,
    path::OPERATORS,
    paint::OPERATORS,
    userpath::OPERATORS,
    device::OPERATORS,
    cmap::OPERATORS,
    font::OPERATORS,
    fontset::OPERATORS,
    show::OPERATORS,
    colour::OPERATORS,
    image::OPERATORS,
    shading::OPERATORS,
    transfer::OPERATORS,
];

/// The names of all operators. Those that begin with `%` are for the machine's own use, and in no dictionary.
pub fn names() -> impl Iterator<Item = &'static str> {
    all().map(|(name, _)| name)
}

fn all() -> impl Iterator<Item = (&'static str, Act)> {
    GROUPS.iter().flat_map(|group| group.iter().copied())
}

/// What operator `op` does.
pub(crate) fn act(op: OpId) -> Act {
    let mut at = usize::from(op.0);
    for group in GROUPS {
        match group.get(at) {
            Some((_, act)) => return *act,
            None => at = at.saturating_sub(group.len()),
        }
    }
    |_| Err(Error::Undefined.into())
}

/// The operator called `name`.
pub(crate) fn named(name: &str) -> Option<OpId> {
    all().position(|(n, _)| n == name).and_then(|at| u16::try_from(at).ok()).map(OpId)
}

/// The name of operator `op`.
pub(crate) fn name_of(op: OpId) -> &'static str {
    all().nth(usize::from(op.0)).map_or("", |(name, _)| name)
}

/// What the operators keep between them, besides the stacks.
#[derive(Debug)]
pub(crate) struct State {
    pub(crate) system: DictId,
    pub(crate) error_dict: DictId,
    pub(crate) error_info: DictId,
    /// What Type 1 fonts keep between them (`internaldict`).
    pub(crate) internal: DictId,
    /// `setglobal` and `setpacking`.
    pub(crate) global: bool,
    pub(crate) packing: bool,
    pub(crate) seed: u32,
    /// The operator that failed last, and the name that was not found.
    pub(crate) command: Option<Object>,
    pub(crate) missing: Option<NameId>,
    /// Resources by category: a dictionary of dictionaries, one that `restore` undoes and a global one.
    pub(crate) resources: DictId,
    pub(crate) global_resources: DictId,
    /// For each `save`: how many files and graphics states there were, and whether memory was global.
    pub(crate) saves: Vec<Saved>,
}

/// What a `save` finds, besides what lies in the memory.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Saved {
    pub(crate) save: u32,
    pub(crate) files: u32,
    pub(crate) states: usize,
    pub(crate) global: bool,
}

/// What the graphics state holds of the program's memory from the beginning.
pub(crate) fn drawing(
    memory: &mut Memory,
    width: f64,
    height: f64,
) -> Result<(DictId, std::rc::Rc<[Object; crate::graphics::KEPT_OBJECTS]>), Error> {
    Ok((device::initial(memory, width, height)?, std::rc::Rc::new(gstate::initial(memory)?)))
}

/// Dictionaries that are always open: `systemdict`, `globaldict` and `userdict` (§3.7.4).
pub(crate) const ALWAYS_OPEN: usize = 3;

impl State {
    /// Fills `systemdict`; and the dictionaries that are open at the beginning.
    pub(crate) fn new(memory: &mut Memory) -> Result<(Self, Vec<DictId>), Error> {
        /// Room for the operators and what else has a name there.
        const SYSTEM: u32 = 512;
        /// Room that `userdict` says it has (Appendix B).
        const USER: u32 = 200;
        let system = memory.new_dict(SYSTEM, true)?;
        let global = memory.new_dict(USER, true)?;
        let user = memory.new_dict(USER, false)?;
        for (at, name) in names().enumerate().filter(|(_, name)| !name.starts_with('%')) {
            let op = OpId(u16::try_from(at).map_err(|_e| Error::LimitCheck)?);
            put(memory, system, name, Object::Operator(op))?;
        }
        let error_dict = memory.new_dict(USER, false)?;
        let error_info = memory.new_dict(USER, false)?;
        let status = memory.new_dict(USER, false)?;
        let server = memory.new_dict(USER, false)?;
        let resources = memory.new_dict(USER, false)?;
        let global_resources = memory.new_dict(USER, true)?;
        let on_error = named("%error").map_or(Object::Null, Object::Operator);
        for error in Error::ALL {
            put(memory, error_dict, error.name(), on_error)?;
        }
        let nothing = Object::procedure(memory.new_array(0, false)?);
        for other in ["handleerror", "timeout", "interrupt"] {
            put(memory, error_dict, other, nothing)?;
        }
        let internal = memory.new_dict(USER, false)?;
        // The fonts a program defines, in local memory and in global: a category of resources like any other.
        let fonts = [memory.new_dict(USER, false)?, memory.new_dict(USER, true)?];
        let encodings = crate::standard::encodings(memory)?;
        put(memory, error_info, "newerror", Object::Bool(false))?;
        parameters::constants(memory, system, status)?;
        device::papers(memory, user)?;
        let state = Self {
            system,
            error_dict,
            error_info,
            internal,
            global: false,
            packing: false,
            seed: 1,
            command: None,
            missing: None,
            resources,
            global_resources,
            saves: Vec::new(),
        };
        // These lie in local memory, and are older than any `save`: the one time global memory refers to it.
        memory.set_founding(true);
        let ours = [
            ("userdict", user),
            ("errordict", error_dict),
            ("$error", error_info),
            ("statusdict", status),
            ("serverdict", server),
        ];
        for (name, dict) in ours {
            put(memory, system, name, Object::dict(dict))?;
        }
        let [own, shared] = fonts.map(Object::dict);
        put(memory, system, "FontDirectory", own)?;
        for name in ["GlobalFontDirectory", "SharedFontDirectory"] {
            put(memory, system, name, shared)?;
        }
        put(memory, resources, font::FONT, own)?;
        put(memory, global_resources, font::FONT, shared)?;
        // Encodings are resources too.
        let known = memory.new_dict(USER, true)?;
        for (name, encoding) in encodings {
            put(memory, system, name, encoding)?;
            put(memory, known, name, encoding)?;
        }
        put(memory, global_resources, "Encoding", Object::dict(known))?;
        memory.set_founding(false);
        put(memory, system, "systemdict", Object::dict(system))?;
        put(memory, system, "globaldict", Object::dict(global))?;
        put(memory, system, "shareddict", Object::dict(global))?;
        memory.set_dict_access(system, Access::ReadOnly)?;
        Ok((state, vec![system, global, user]))
    }
}

/// Sets `name` in `dict`.
pub(crate) fn put(
    memory: &mut Memory,
    dict: DictId,
    name: &str,
    value: Object,
) -> Result<(), Error> {
    let name = memory.name(name.as_bytes())?;
    memory.put(dict, Object::name(name), value)
}

/// Two numbers of one kind.
pub(crate) enum Pair {
    Ints(i32, i32),
    Reals(f32, f32),
}

/// Operands by kind: each takes one off the stack, or says that it is of another.
impl Machine<'_> {
    pub(crate) fn pop(&mut self) -> Result<Object, Error> {
        self.operands.pop()
    }

    pub(crate) fn push(&mut self, object: Object) -> Done {
        Ok(self.operands.push(object)?)
    }

    pub(crate) fn pop_int(&mut self) -> Result<i32, Error> {
        match self.pop()? {
            Object::Int(v) => Ok(v),
            _ => Err(Error::TypeCheck),
        }
    }

    /// An integer that is not below 0.
    pub(crate) fn pop_count(&mut self) -> Result<u32, Error> {
        u32::try_from(self.pop_int()?).map_err(|_e| Error::RangeCheck)
    }

    pub(crate) fn pop_number(&mut self) -> Result<f32, Error> {
        self.pop()?.number().ok_or(Error::TypeCheck)
    }

    pub(crate) fn pop_pair(&mut self) -> Result<Pair, Error> {
        let (b, a) = (self.pop()?, self.pop()?);
        match (a, b) {
            (Object::Int(a), Object::Int(b)) => Ok(Pair::Ints(a, b)),
            _ => Ok(Pair::Reals(
                a.number().ok_or(Error::TypeCheck)?,
                b.number().ok_or(Error::TypeCheck)?,
            )),
        }
    }

    pub(crate) fn pop_bool(&mut self) -> Result<bool, Error> {
        match self.pop()? {
            Object::Bool(v) => Ok(v),
            _ => Err(Error::TypeCheck),
        }
    }

    /// An array to be executed.
    pub(crate) fn pop_procedure(&mut self) -> Result<Part, Error> {
        match self.pop()? {
            Object::Array { part, access, .. } if access >= Access::ExecuteOnly => Ok(part),
            Object::Array { .. } => Err(Error::InvalidAccess),
            _ => Err(Error::TypeCheck),
        }
    }

    /// An array that allows `access`.
    pub(crate) fn pop_array(&mut self, needed: Access) -> Result<Part, Error> {
        match self.pop()? {
            Object::Array { part, access, .. } if access >= needed => Ok(part),
            Object::Array { .. } => Err(Error::InvalidAccess),
            _ => Err(Error::TypeCheck),
        }
    }

    pub(crate) fn pop_string(&mut self, needed: Access) -> Result<Part, Error> {
        match self.pop()? {
            Object::String { part, access, .. } if access >= needed => Ok(part),
            Object::String { .. } => Err(Error::InvalidAccess),
            _ => Err(Error::TypeCheck),
        }
    }

    pub(crate) fn pop_dict(&mut self, needed: Access) -> Result<DictId, Error> {
        match self.pop()? {
            Object::Dict { id, .. } if self.memory.dict_access(id) >= needed => Ok(id),
            Object::Dict { .. } => Err(Error::InvalidAccess),
            _ => Err(Error::TypeCheck),
        }
    }

    /// Takes the last opened dictionary from the stack of them.
    pub(crate) fn end_dict(&mut self) -> Result<(), Error> {
        if self.dicts.len() <= ALWAYS_OPEN {
            return Err(Error::DictStackUnderflow);
        }
        self.dicts.pop();
        Ok(())
    }

    pub(crate) fn pop_file(&mut self) -> Result<FileId, Error> {
        match self.pop()? {
            Object::File { id, .. } => Ok(id),
            _ => Err(Error::TypeCheck),
        }
    }

    /// What may be the key of a dictionary: a string is as good as the name it spells, and a real without a
    /// fraction as the integer (§3.3.9).
    pub(crate) fn key(&mut self, object: Object) -> Result<Object, Error> {
        match object {
            Object::Null => Err(Error::TypeCheck),
            Object::String { part, .. } => {
                let text = self.memory.bytes(part).to_vec();
                Ok(Object::name(self.memory.name(&text)?))
            }
            Object::Real(v) => {
                // Exactly a whole number: nothing is cut off.
                let int = crate::number::cut(v).filter(|_| v.fract() == 0.0);
                Ok(int.map_or(object, Object::Int))
            }
            other => Ok(other.with_exec(false)),
        }
    }

    pub(crate) fn pop_key(&mut self) -> Result<Object, Error> {
        let object = self.pop()?;
        self.key(object)
    }

    /// The text of a name or a string.
    pub(crate) fn pop_text(&mut self) -> Result<Vec<u8>, Error> {
        match self.pop()? {
            Object::Name { id, .. } => Ok(self.memory.name_text(id).to_vec()),
            Object::String { part, .. } => Ok(self.memory.bytes(part).to_vec()),
            _ => Err(Error::TypeCheck),
        }
    }

    pub(crate) fn push_name(&mut self, text: &[u8], exec: bool) -> Done {
        let id = self.memory.name(text)?;
        self.push(Object::Name { id, exec })
    }

    /// The items above the last mark, and the mark, off the stack.
    pub(crate) fn pop_to_mark(&mut self) -> Result<Vec<Object>, Error> {
        let count = self.above_mark()?;
        let items = self.operands.top(count)?.to_vec();
        self.operands.drop(count.saturating_add(1));
        Ok(items)
    }

    /// How many items there are above the last mark.
    pub(crate) fn above_mark(&mut self) -> Result<usize, Error> {
        let place = self.operands.all().iter().rev().position(|o| *o == Object::Mark);
        self.owe(place.unwrap_or(self.operands.len()));
        place.ok_or(Error::UnmatchedMark)
    }
}

/// A result that is a real: one that is no number is an error.
pub(crate) fn finite(v: f32) -> Result<Object, Halt> {
    if v.is_finite() { Ok(Object::Real(v)) } else { Err(Error::UndefinedResult.into()) }
}

/// See [`Machine::shown`]; `depth` levels down.
pub(crate) fn shown(m: &Machine<'_>, object: Object, depth: u32) -> String {
    /// Levels that are shown: what lies deeper is `...`, and so is what contains itself.
    const LEVELS: u32 = 6;
    let text = |bytes: &[u8]| bytes.escape_ascii().to_string();
    match object {
        Object::Null => "null".to_owned(),
        Object::Mark => "mark".to_owned(),
        Object::Name { id, exec } => {
            format!("{}{}", if exec { "" } else { "/" }, text(m.memory.name_text(id)))
        }
        Object::Operator(op) => format!("--{}--", name_of(op)),
        Object::String { part, .. } => format!("({})", text(m.memory.bytes(part))),
        Object::Array { .. } if depth >= LEVELS => "...".to_owned(),
        Object::Array { part, exec, .. } => {
            let deeper = depth.saturating_add(1);
            let items: Vec<String> =
                m.memory.items(part).iter().map(|o| shown(m, *o, deeper)).collect();
            let (open, close) = if exec { ('{', '}') } else { ('[', ']') };
            format!("{open}{}{close}", items.join(" "))
        }
        Object::Dict { id, .. } => format!("dict:{}", m.memory.dict_len(id)),
        Object::File { .. } => "file".to_owned(),
        Object::Save(_) => "save".to_owned(),
        Object::Font(_) => "font".to_owned(),
        Object::State(_) => "gstate".to_owned(),
        Object::Bool(_) | Object::Int(_) | Object::Real(_) => {
            String::from_utf8_lossy(&convert::spelt(m, object)).into_owned()
        }
    }
}
