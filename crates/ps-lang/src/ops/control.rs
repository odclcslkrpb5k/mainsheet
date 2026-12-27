//! Control operators (§8.1): they only put on the stack what is to be under way; the machine does the rest.

use super::Pair;
use crate::error::Error;
use crate::machine::{End, Frame, Halt, Machine};
use crate::object::{Access, Object};

/// The group, as the table in `ops.rs` has it.
pub(super) const OPERATORS: super::Group = &[
    ("exec", |m| {
        let object = m.pop()?;
        m.push_frame(Frame::One(object))
    }),
    ("if", |m| {
        let (body, holds) = (m.pop_procedure()?, m.pop_bool()?);
        if holds { m.enter(body) } else { Ok(()) }
    }),
    ("ifelse", |m| {
        let (no, yes) = (m.pop_procedure()?, m.pop_procedure()?);
        let holds = m.pop_bool()?;
        m.enter(if holds { yes } else { no })
    }),
    ("for", |m| {
        let body = m.pop_procedure()?;
        let limit = m.pop()?;
        let frame = match (m.pop_pair()?, limit) {
            (Pair::Ints(first, step), Object::Int(limit)) => {
                Frame::CountInt { next: first.into(), step: step.into(), limit: limit.into(), body }
            }
            (pair, limit) => {
                let limit = limit.number().ok_or(Error::TypeCheck)?;
                let (next, step) = match pair {
                    Pair::Ints(a, b) => (crate::number::real(a), crate::number::real(b)),
                    Pair::Reals(a, b) => (a, b),
                };
                Frame::CountReal { next, step, limit, body }
            }
        };
        m.push_frame(frame)
    }),
    ("repeat", |m| {
        let body = m.pop_procedure()?;
        let left = m.pop_count()?;
        m.push_frame(Frame::Repeat { left, body })
    }),
    ("loop", |m| {
        let body = m.pop_procedure()?;
        m.push_frame(Frame::Loop { body })
    }),
    ("forall", |m| {
        let body = m.pop_procedure()?;
        let of = m.pop()?;
        let allowed = match of {
            Object::Array { access, .. } | Object::String { access, .. } => {
                access >= Access::ReadOnly
            }
            Object::Dict { id, .. } => m.memory.dict_access(id) >= Access::ReadOnly,
            _ => return Err(Error::TypeCheck.into()),
        };
        if !allowed {
            return Err(Error::InvalidAccess.into());
        }
        m.push_frame(Frame::Each { of, next: 0, body })
    }),
    ("exit", |m| {
        // Out of the innermost loop, but not out of a file or a `stopped` (§8.2).
        while let Some(frame) = m.frames.pop() {
            match frame {
                Frame::Repeat { .. }
                | Frame::Loop { .. }
                | Frame::CountInt { .. }
                | Frame::CountReal { .. }
                | Frame::Walk(_)
                | Frame::Each { .. } => return Ok(()),
                Frame::Stopped
                | Frame::File { .. }
                | Frame::Show(_)
                | Frame::Built { .. }
                | Frame::Image(_)
                | Frame::Ink(_)
                | Frame::Tile { .. }
                | Frame::Curve(_) => {
                    m.frames.push(frame);
                    return Err(Error::InvalidExit.into());
                }
                Frame::Procedure { .. } | Frame::One(_) | Frame::Again(_) | Frame::Give(_) => {}
            }
        }
        Err(Error::InvalidExit.into())
    }),
    ("stop", |_| Err(Halt::Stop)),
    ("stopped", |m| {
        let object = m.pop()?;
        m.push_frame(Frame::Stopped)?;
        m.push_frame(Frame::One(object))
    }),
    ("countexecstack", |m| {
        let count = i32::try_from(m.frames.len()).unwrap_or(i32::MAX);
        m.push(Object::Int(count))
    }),
    // Nothing of what is under way is shown to the program: the array comes back empty.
    ("execstack", |m| {
        let part = m.pop_array(Access::Unlimited)?.part(0, 0).ok_or(Error::RangeCheck)?;
        m.push(Object::array(part))
    }),
    ("quit", |_| Err(Halt::End(End::Finished))),
    // What `errordict` holds at the beginning: the command goes, and the program is stopped (§3.11.2).
    ("%error", |m| {
        m.pop()?;
        Err(Halt::Stop)
    }),
    // The end of an `eexec`: the `systemdict` it opened is closed again.
    ("%endeexec", |m| {
        end_eexec(m);
        Ok(())
    }),
    // Writes nothing: what is there is what the viewer says.
    ("handleerror", |_| Ok(())),
];

fn end_eexec(m: &mut Machine<'_>) {
    if m.dicts.len() > super::ALWAYS_OPEN && m.dicts.last() == Some(&m.state.system) {
        m.dicts.pop();
    }
}
