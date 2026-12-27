//! File operators and filters (§8.1, §3.8, §3.13). The document is the one file there is; what is written goes nowhere,
//! and is counted.

use crate::decode::{
    Base85, Decoder, Eexec, Fax, Hexadecimal, Jpeg, Lzw, Predictor, RunLength, SubFile,
};
use crate::error::Error;
use crate::files::{DOCUMENT, More};
use crate::lexer;
use crate::machine::{Done, Frame, Halt, Machine};
use crate::object::{Access, DictId, FileId, Object, Part};

/// The group, as the table in `ops.rs` has it.
pub(super) const OPERATORS: super::Group = &[
    ("currentfile", |m| {
        let id = current(m)?;
        m.push(Object::File { id, exec: false })
    }),
    ("file", |m| {
        let access = m.pop_text()?;
        let name = m.pop_text()?;
        let id = match (name.as_slice(), access.first()) {
            (b"%stdin" | b"%lineedit" | b"%statementedit", Some(b'r')) => DOCUMENT,
            (b"%stdout" | b"%stderr", Some(b'w' | b'a')) => m.files.sink()?,
            (b"%stdin" | b"%stdout" | b"%stderr", _) => return Err(Error::InvalidFileAccess.into()),
            _ => return Err(Error::UndefinedFileName.into()),
        };
        m.push(Object::File { id, exec: false })
    }),
    ("run", |m| no_file(m, 1)),
    ("deletefile", |m| no_file(m, 1)),
    ("renamefile", |m| no_file(m, 2)),
    ("filenameforall", |m| {
        for _ in 0..3 {
            m.pop()?;
        }
        Ok(())
    }),
    ("status", |m| {
        let is = match m.pop()? {
            Object::File { id, .. } => m.files.is_open(id),
            // The name of a file: there is none.
            Object::String { .. } => false,
            _ => return Err(Error::TypeCheck.into()),
        };
        m.push(Object::Bool(is))
    }),
    ("closefile", |m| {
        let id = m.pop_file()?;
        m.files.close(id);
        Ok(())
    }),
    ("flushfile", |m| {
        let id = m.pop_file()?;
        match m.files.flush(id)? {
            More::Ask(file, procedure) => Err(Halt::Ask(file, procedure)),
            More::Some | More::None => Ok(()),
        }
    }),
    ("flush", |_| Ok(())),
    ("bytesavailable", |m| {
        let id = m.pop_file()?;
        let there = m.files.window(id).len();
        // What a filter will give is not known before it has.
        let count = if m.files.has_ended(id) && there > 0 {
            i32::try_from(there).unwrap_or(i32::MAX)
        } else {
            -1
        };
        m.push(Object::Int(count))
    }),
    ("fileposition", |m| {
        let id = m.pop_file()?;
        let at = m.files.position(id).ok_or(Error::Io)?;
        m.push(Object::Int(i32::try_from(at).unwrap_or(i32::MAX)))
    }),
    // The document is read once, from its beginning to its end.
    ("setfileposition", |m| {
        m.pop_int()?;
        m.pop_file()?;
        Err(Error::Io.into())
    }),
    ("resetfile", |m| m.pop_file().map(|_| ()).map_err(Into::into)),
    ("read", |m| {
        let id = m.pop_file()?;
        ready(m, id, 1)?;
        let byte = m.files.window(id).first().copied();
        if let Some(byte) = byte {
            m.files.consume(id, 1);
            m.files.settle(id)?;
            m.push(Object::Int(i32::from(byte)))?;
        }
        m.push(Object::Bool(byte.is_some()))
    }),
    ("readstring", |m| {
        let (into, id) = (m.pop_string(Access::Unlimited)?, m.pop_file()?);
        if into.is_empty() {
            return Err(Error::RangeCheck.into());
        }
        let wanted = usize::try_from(into.len()).unwrap_or(usize::MAX);
        ready(m, id, wanted)?;
        let bytes = m.files.window(id).get(..wanted).unwrap_or(m.files.window(id)).to_vec();
        m.files.consume(id, bytes.len());
        m.files.settle(id)?;
        filled(m, into, &bytes)
    }),
    ("readhexstring", read_hexadecimal),
    ("readline", read_line),
    ("write", |m| written(m, |object| matches!(object, Object::Int(_)))),
    ("writestring", |m| written(m, |object| matches!(object, Object::String { .. }))),
    ("writehexstring", |m| written(m, |object| matches!(object, Object::String { .. }))),
    ("print", |m| {
        let part = m.pop_string(Access::ReadOnly)?;
        m.charge(u64::from(part.len()))
    }),
    ("=", dropped),
    ("==", dropped),
    ("===", dropped),
    ("stack", |m| m.charge(u64::try_from(m.operands.len()).unwrap_or(u64::MAX))),
    ("pstack", |m| m.charge(u64::try_from(m.operands.len()).unwrap_or(u64::MAX))),
    ("printobject", |m| {
        m.pop_int()?;
        dropped(m)
    }),
    ("writeobject", |m| {
        m.pop_int()?;
        m.pop()?;
        m.pop_file().map(|_| ()).map_err(Into::into)
    }),
    ("filter", filter),
    ("%reusable", gathered),
    ("eexec", |m| {
        let id = match m.pop()? {
            Object::File { id, .. } => id,
            Object::String { part, .. } => {
                let bytes = m.memory.bytes(part).to_vec();
                m.files.of_bytes(bytes)?
            }
            _ => return Err(Error::TypeCheck.into()),
        };
        let id = m.files.filter(Decoder::Eexec(Eexec::default()), id)?;
        m.open_dict(m.state.system)?;
        let end = super::named("%endeexec").map_or(Object::Null, Object::Operator);
        m.push_frame(Frame::One(end))?;
        m.push_frame(Frame::File { id, building: None })
    }),
];

/// The file that the program is read from; without one, a file that is at its end (§8.2).
pub(super) fn current(m: &mut Machine<'_>) -> Result<FileId, Error> {
    m.owe(m.frames.len());
    let id = m.frames.iter().rev().find_map(|frame| match frame {
        Frame::File { id, .. } => Some(*id),
        _ => None,
    });
    id.map_or_else(|| m.files.of_bytes(Vec::new()), Ok)
}

/// What the hexadecimal digits in `from` say, as a file.
pub(super) fn hexadecimal(m: &mut Machine<'_>, from: FileId) -> Result<FileId, Error> {
    m.files.filter(Decoder::Hexadecimal(Hexadecimal::default()), from)
}

fn no_file(m: &mut Machine<'_>, names: usize) -> Done {
    for _ in 0..names {
        m.pop_text()?;
    }
    Err(Error::UndefinedFileName.into())
}

fn dropped(m: &mut Machine<'_>) -> Done {
    m.pop().map(|_| ()).map_err(Into::into)
}

fn written(m: &mut Machine<'_>, fits: fn(Object) -> bool) -> Done {
    let object = m.pop()?;
    let id = m.pop_file()?;
    if !fits(object) {
        return Err(Error::TypeCheck.into());
    }
    if !m.files.is_sink(id) {
        return Err(Error::InvalidAccess.into());
    }
    if let Object::String { part, .. } = object {
        m.charge(u64::from(part.len()))?;
    }
    Ok(())
}

/// Has `count` bytes of `id` ready, or all there are.
pub(crate) fn ready(m: &mut Machine<'_>, id: FileId, count: usize) -> Done {
    while m.files.window(id).len() < count && !m.files.has_ended(id) {
        if let More::Ask(file, procedure) = m.files.more(id)? {
            return Err(Halt::Ask(file, procedure));
        }
        // A filter may turn much into little: it is charged as it goes.
        m.charge(16)?;
    }
    Ok(())
}

/// Puts `bytes` into the string `into`: the part they fill, and whether that is all of it.
fn filled(m: &mut Machine<'_>, into: Part, bytes: &[u8]) -> Done {
    let len = u32::try_from(bytes.len()).map_err(|_e| Error::RangeCheck)?;
    super::convert::write(m, into, bytes)?;
    m.push(Object::Bool(len == into.len()))
}

fn read_hexadecimal(m: &mut Machine<'_>) -> Done {
    let (into, id) = (m.pop_string(Access::Unlimited)?, m.pop_file()?);
    if into.is_empty() {
        return Err(Error::RangeCheck.into());
    }
    let wanted = usize::try_from(into.len()).unwrap_or(usize::MAX);
    let mut looked = 0usize;
    loop {
        // Characters that are no digits are passed over (§8.2).
        let digits = |b: &u8| char::from(*b).to_digit(16);
        let window = m.files.window(id);
        let mut bytes: Vec<u8> = Vec::new();
        let mut half = None;
        let mut used = 0usize;
        for byte in window {
            used = used.saturating_add(1);
            let Some(digit) = digits(byte) else { continue };
            match half.take() {
                None => half = Some(digit),
                Some(high) => {
                    bytes.push(lexer::pair(high, digit));
                    if bytes.len() == wanted {
                        break;
                    }
                }
            }
        }
        if bytes.len() == wanted || m.files.has_ended(id) {
            m.files.consume(id, used);
            m.files.settle(id)?;
            return filled(m, into, &bytes);
        }
        looked = looked.saturating_add(window.len());
        m.charge(u64::try_from(looked).unwrap_or(u64::MAX))?;
        if let More::Ask(file, procedure) = m.files.more(id)? {
            return Err(Halt::Ask(file, procedure));
        }
    }
}

fn read_line(m: &mut Machine<'_>) -> Done {
    let (into, id) = (m.pop_string(Access::Unlimited)?, m.pop_file()?);
    let room = usize::try_from(into.len()).unwrap_or(usize::MAX);
    loop {
        let window = m.files.window(id);
        let end = window.iter().position(|b| matches!(b, b'\n' | b'\r'));
        // Whether a newline follows a return may be known only when more has come.
        let is_known = end.is_some_and(|at| {
            window.get(at) == Some(&b'\n')
                || window.get(at.saturating_add(1)).is_some()
                || m.files.has_ended(id)
        });
        let ended = m.files.has_ended(id);
        if is_known || ended {
            let len = end.unwrap_or(window.len());
            if len > room {
                return Err(Error::RangeCheck.into());
            }
            let line = window.get(..len).unwrap_or_default().to_vec();
            let mark = match window.get(len..) {
                Some([b'\r', b'\n', ..]) => 2,
                Some([_, ..]) => 1,
                _ => 0,
            };
            m.files.consume(id, len.saturating_add(mark));
            super::convert::write(m, into, &line)?;
            return m.push(Object::Bool(end.is_some()));
        }
        if window.len() > room.saturating_add(1) {
            return Err(Error::RangeCheck.into());
        }
        m.charge(u64::try_from(window.len()).unwrap_or(u64::MAX))?;
        if let More::Ask(file, procedure) = m.files.more(id)? {
            return Err(Halt::Ask(file, procedure));
        }
    }
}

/// `source [parameters] name filter file`.
fn filter(m: &mut Machine<'_>) -> Done {
    let name = m.pop_text()?;
    if name.ends_with(b"Encode") {
        return encode(m, &name);
    }
    if name == b"SubFileDecode" {
        return sub_file(m);
    }
    let parameters = match m.operands.peek(0)? {
        Object::Dict { id, .. } => {
            m.pop()?;
            Some(id)
        }
        _ => None,
    };
    if name == b"ReusableStreamDecode" {
        return reusable(m, parameters);
    }
    let source = source(m)?;
    let decoder = match name.as_slice() {
        b"ASCIIHexDecode" => Decoder::Hexadecimal(Hexadecimal::default()),
        b"ASCII85Decode" => Decoder::Base85(Base85::default()),
        b"RunLengthDecode" => Decoder::RunLength(RunLength::default()),
        b"LZWDecode" => {
            let early = number(m, parameters, "EarlyChange", 1)? != 0;
            predicted(m, parameters, Decoder::Lzw(Box::new(Lzw::new(early))))?
        }
        b"FlateDecode" => predicted(m, parameters, Decoder::Flate(Box::default()))?,
        b"DCTDecode" => {
            let transform = match entry(m, parameters, "ColorTransform")? {
                Some(Object::Int(v)) => Some(v),
                _ => None,
            };
            Decoder::Jpeg(Box::new(Jpeg::new(transform)))
        }
        b"CCITTFaxDecode" => {
            let count = |m: &mut Machine<'_>, name: &str, usual: i32| {
                let value = number(m, parameters, name, usual)?;
                u32::try_from(value).map_err(|_e| Halt::Error(Error::RangeCheck))
            };
            let kind = number(m, parameters, "K", 0)?;
            let (columns, rows) = (count(m, "Columns", 1728)?, count(m, "Rows", 0)?);
            let is = |object: Option<Object>| object == Some(Object::Bool(true));
            let aligned = is(entry(m, parameters, "EncodedByteAlign")?);
            let black_is_one = is(entry(m, parameters, "BlackIs1")?);
            Decoder::Fax(Box::new(Fax::new(kind, columns, rows, aligned, !black_is_one)))
        }
        _ => return Err(Error::Undefined.into()),
    };
    let id = m.files.filter(decoder, source)?;
    m.push(Object::File { id, exec: false })
}

/// `ReusableStreamDecode` (§3.13.4): all of the source is read now, through the filters its dictionary names, for the
/// program may go on reading the same file in the meantime; from then on it is a file of its own.
fn reusable(m: &mut Machine<'_>, parameters: Option<DictId>) -> Done {
    let listed = |object: Option<Object>, m: &Machine<'_>| match object {
        Some(Object::Array { part, .. }) => m.memory.items(part).to_vec(),
        Some(Object::Null) | None => Vec::new(),
        Some(one) => vec![one],
    };
    let filters = entry(m, parameters, "Filter")?;
    let filters = listed(filters, m);
    if !filters.is_empty() {
        let given = entry(m, parameters, "DecodeParms")?;
        let given = listed(given, m);
        for (at, filter_name) in filters.into_iter().enumerate() {
            if let Some(dict @ Object::Dict { .. }) = given.get(at) {
                m.push(*dict)?;
            }
            m.push(filter_name)?;
            filter(m)?;
        }
        // Once more, with what they have made of the source: this may take several turns, and they are made only once.
        let again = super::named("%reusable").map_or(Object::Null, Object::Operator);
        return m.push_frame(crate::machine::Frame::One(again));
    }
    gathered(m)
}

/// Reads the file on top to its end, and leaves one of bytes in its place.
fn gathered(m: &mut Machine<'_>) -> Done {
    if !matches!(m.operands.peek(0)?, Object::File { .. }) {
        // As a file first: a procedure is asked more than once, and always for the same one.
        let id = source(m)?;
        let again = super::named("%reusable").map_or(Object::Null, Object::Operator);
        m.push_frame(crate::machine::Frame::One(again))?;
        return m.push(Object::File { id, exec: false });
    }
    let id = m.pop_file()?;
    ready(m, id, usize::MAX)?;
    let bytes = m.files.window(id).to_vec();
    m.charge(u64::try_from(bytes.len()).unwrap_or(u64::MAX))?;
    m.files.consume(id, bytes.len());
    m.files.settle(id)?;
    let id = m.files.of_bytes(bytes)?;
    m.push(Object::File { id, exec: false })
}

/// What a filter reads from: a file, a string, or a procedure that gives strings.
fn source(m: &mut Machine<'_>) -> Result<FileId, Halt> {
    match m.pop()? {
        Object::File { id, .. } => Ok(id),
        Object::String { part, .. } => {
            m.charge(u64::from(part.len()) / 8)?;
            let bytes = m.memory.bytes(part).to_vec();
            Ok(m.files.of_bytes(bytes)?)
        }
        procedure @ Object::Array { .. } => Ok(m.files.of_procedure(procedure)?),
        _ => Err(Error::TypeCheck.into()),
    }
}

/// An encoding filter: it takes what is written, and gives it to nobody.
fn encode(m: &mut Machine<'_>, name: &[u8]) -> Done {
    if matches!(m.operands.peek(0)?, Object::Dict { .. }) {
        m.pop()?;
    }
    if name == b"RunLengthEncode" {
        m.pop_int()?;
    }
    m.pop()?;
    let id = m.files.sink()?;
    m.push(Object::File { id, exec: false })
}

fn sub_file(m: &mut Machine<'_>) -> Done {
    /// The longest mark: a table goes with it that is eight times as long.
    const LONGEST: usize = 1 << 16;
    let (mark, count) = match m.pop()? {
        Object::Dict { id, .. } => {
            let count = number(m, Some(id), "EODCount", 0)?;
            let mark = match entry(m, Some(id), "EODString")? {
                Some(Object::String { part, .. }) => m.memory.bytes(part).to_vec(),
                Some(_) => return Err(Error::TypeCheck.into()),
                None => Vec::new(),
            };
            (mark, u32::try_from(count).map_err(|_e| Error::RangeCheck)?)
        }
        Object::String { part, .. } => (m.memory.bytes(part).to_vec(), m.pop_count()?),
        _ => return Err(Error::TypeCheck.into()),
    };
    if matches!(m.operands.peek(0)?, Object::Dict { .. }) {
        m.pop()?;
    }
    if mark.len() > LONGEST {
        return Err(Error::LimitCheck.into());
    }
    m.charge(u64::try_from(mark.len()).unwrap_or(u64::MAX))?;
    let source = source(m)?;
    let id = m.files.filter(Decoder::SubFile(SubFile::new(mark, u64::from(count))), source)?;
    m.push(Object::File { id, exec: false })
}

/// Entry `name` of a dictionary, if there is one.
pub(crate) fn entry(
    m: &mut Machine<'_>,
    dict: Option<DictId>,
    name: &str,
) -> Result<Option<Object>, Error> {
    let Some(dict) = dict else { return Ok(None) };
    let key = Object::name(m.memory.name(name.as_bytes())?);
    Ok(m.memory.get(dict, key).filter(|o| *o != Object::Null))
}

/// The integer it holds, or `usual`.
pub(crate) fn number(
    m: &mut Machine<'_>,
    dict: Option<DictId>,
    name: &str,
    usual: i32,
) -> Result<i32, Error> {
    match entry(m, dict, name)? {
        None => Ok(usual),
        Some(Object::Int(v)) => Ok(v),
        Some(_) => Err(Error::TypeCheck),
    }
}

/// `decoder`, and after it what undoes the prediction that `parameters` tell of.
fn predicted(
    m: &mut Machine<'_>,
    parameters: Option<DictId>,
    decoder: Decoder,
) -> Result<Decoder, Error> {
    let kind = number(m, parameters, "Predictor", 1)?;
    if kind < 2 {
        return Ok(decoder);
    }
    let colours = number(m, parameters, "Colors", 1)?;
    let bits = number(m, parameters, "BitsPerComponent", 8)?;
    let columns = number(m, parameters, "Columns", 1)?;
    let rows = Predictor::new(kind, colours, bits, columns).ok_or(Error::RangeCheck)?;
    // Two rows are set aside, whether any comes or not.
    m.owe(rows.row_bytes() / 8);
    Ok(Decoder::Predicted(Box::new(decoder), Box::new(rows)))
}
