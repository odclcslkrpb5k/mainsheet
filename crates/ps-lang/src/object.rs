//! The objects a program works with (PostScript Language Reference, §3.3): 16 bytes each, copied freely.
//! Composite ones say where their value lies in [`crate::memory::Memory`]; nothing here owns anything, so
//! letting go of a structure, however deep, is no work.

/// What may be done with a composite object's value (§3.3.2), from everything to nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum Access {
    None,
    ExecuteOnly,
    ReadOnly,
    #[default]
    Unlimited,
}

/// A part of a block of memory: `len` cells or bytes from `start`, in global memory or local.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Part {
    pub(crate) start: u32,
    pub(crate) len: u32,
    pub(crate) global: bool,
}

impl Part {
    /// How many cells or bytes it has.
    #[must_use]
    pub fn len(&self) -> u32 {
        self.len
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The `len` cells from `from` on, if it has them.
    #[must_use]
    pub fn part(&self, from: u32, len: u32) -> Option<Self> {
        let end = from.checked_add(len)?;
        let start = self.start.checked_add(from)?;
        (end <= self.len).then_some(Self { start, len, global: self.global })
    }

    /// The first `most` cells, or all it has.
    #[must_use]
    pub fn head(&self, most: u32) -> Self {
        Self { len: self.len.min(most), ..*self }
    }
}

/// A name, by its number among all names seen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct NameId(pub(crate) u32);

/// A dictionary, by its number in global memory or local.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DictId {
    pub(crate) at: u32,
    pub(crate) global: bool,
}

/// A file: its place among those that are open, and its number among all that ever were, so that one that is long
/// closed is not taken for another in its place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileId {
    pub(crate) at: u32,
    pub(crate) serial: u32,
}

/// An operator, by its place in the table ([`crate::ops`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpId(pub(crate) u16);

/// One object.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Object {
    Null,
    Mark,
    Bool(bool),
    Int(i32),
    Real(f32),
    Name {
        id: NameId,
        exec: bool,
    },
    Operator(OpId),
    String {
        part: Part,
        exec: bool,
        access: Access,
    },
    Array {
        part: Part,
        exec: bool,
        access: Access,
        packed: bool,
    },
    Dict {
        id: DictId,
        exec: bool,
    },
    File {
        id: FileId,
        exec: bool,
    },
    /// A `save`, by its number.
    Save(u32),
    /// The mark a font gets when it is defined.
    Font(u32),
    /// A graphics state that `gstate` made, by its number.
    State(u32),
}

// The memory limits count on it (`memory.rs`).
const _: () = assert!(size_of::<Object>() == 16, "an object takes 16 bytes");

impl Object {
    #[must_use]
    pub fn name(id: NameId) -> Self {
        Self::Name { id, exec: false }
    }

    #[must_use]
    pub fn string(part: Part) -> Self {
        Self::String { part, exec: false, access: Access::Unlimited }
    }

    #[must_use]
    pub fn array(part: Part) -> Self {
        Self::Array { part, exec: false, access: Access::Unlimited, packed: false }
    }

    #[must_use]
    pub fn procedure(part: Part) -> Self {
        Self::Array { part, exec: true, access: Access::Unlimited, packed: false }
    }

    /// The same array, packed or not: only `type` tells them apart, and that it cannot be written.
    #[must_use]
    pub fn packed(self, to: bool) -> Self {
        let Self::Array { part, exec, .. } = self else { return self };
        if to { Self::Array { part, exec, access: Access::ReadOnly, packed: true } } else { self }
    }

    #[must_use]
    pub fn dict(id: DictId) -> Self {
        Self::Dict { id, exec: false }
    }

    /// The number it is, as a real.
    #[must_use]
    pub fn number(self) -> Option<f32> {
        #[expect(clippy::wildcard_enum_match_arm, reason = "two of the kinds are numbers")]
        match self {
            Self::Int(v) => Some(crate::number::real(v)),
            Self::Real(v) => Some(v),
            _ => None,
        }
    }

    /// Whether it is to be executed, and not pushed.
    #[must_use]
    pub fn is_executable(self) -> bool {
        match self {
            Self::Name { exec, .. }
            | Self::String { exec, .. }
            | Self::Array { exec, .. }
            | Self::Dict { exec, .. }
            | Self::File { exec, .. } => exec,
            Self::Operator(_) => true,
            Self::Null
            | Self::Mark
            | Self::Bool(_)
            | Self::Int(_)
            | Self::Real(_)
            | Self::Save(_)
            | Self::State(_)
            | Self::Font(_) => false,
        }
    }

    /// The same object, to be executed or not.
    #[must_use]
    pub fn with_exec(self, to: bool) -> Self {
        match self {
            Self::Name { id, .. } => Self::Name { id, exec: to },
            Self::String { part, access, .. } => Self::String { part, exec: to, access },
            Self::Array { part, access, packed, .. } => {
                Self::Array { part, exec: to, access, packed }
            }
            Self::Dict { id, .. } => Self::Dict { id, exec: to },
            Self::File { id, .. } => Self::File { id, exec: to },
            Self::Null
            | Self::Mark
            | Self::Bool(_)
            | Self::Int(_)
            | Self::Real(_)
            | Self::Operator(_)
            | Self::Save(_)
            | Self::State(_)
            | Self::Font(_) => self,
        }
    }

    /// Whether its value lies in local memory, which global memory may not refer to (§3.7.2).
    #[must_use]
    pub fn is_local(self) -> bool {
        match self {
            Self::String { part, .. } | Self::Array { part, .. } => !part.global && part.len > 0,
            Self::Dict { id, .. } => !id.global,
            Self::File { .. } | Self::Save(_) | Self::State(_) => true,
            Self::Null
            | Self::Mark
            | Self::Bool(_)
            | Self::Int(_)
            | Self::Real(_)
            | Self::Name { .. }
            | Self::Operator(_)
            | Self::Font(_) => false,
        }
    }

    /// What `type` calls it (§8.2).
    #[must_use]
    pub fn type_name(self) -> &'static [u8] {
        match self {
            Self::Null => b"nulltype",
            Self::Mark => b"marktype",
            Self::Bool(_) => b"booleantype",
            Self::Int(_) => b"integertype",
            Self::Real(_) => b"realtype",
            Self::Name { .. } => b"nametype",
            Self::Operator(_) => b"operatortype",
            Self::String { .. } => b"stringtype",
            Self::Array { packed: true, .. } => b"packedarraytype",
            Self::Array { .. } => b"arraytype",
            Self::Dict { .. } => b"dicttype",
            Self::File { .. } => b"filetype",
            Self::Save(_) => b"savetype",
            Self::Font(_) => b"fonttype",
            Self::State(_) => b"gstatetype",
        }
    }
}
