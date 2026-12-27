//! Coordinate systems and matrices (§8.1). In a program a matrix is an array of six numbers; here its entries are kept
//! in double precision, so that a drawing of many small steps does not creep.

use mainsheet_raster::{Budget, Exhausted, Point, Transform};

use super::finite;
use crate::error::Error;
use crate::graphics::{DEFAULT_MATRIX, Graphics};
use crate::machine::{Done, Halt, Machine};
use crate::number;
use crate::object::{Access, Object, Part};

/// The group, as the table in `ops.rs` has it.
pub(super) const OPERATORS: super::Group = &[
    ("matrix", |m| {
        let part = m.memory.new_array(ENTRIES, m.state.global)?;
        m.write_matrix(part, &Transform::IDENTITY)?;
        m.push(Object::array(part))
    }),
    ("identmatrix", |m| fill_in(m, |_| Transform::IDENTITY)),
    ("defaultmatrix", |m| fill_in(m, |_| DEFAULT_MATRIX)),
    ("currentmatrix", |m| fill_in(m, |g| g.look.matrix)),
    ("initmatrix", |m| {
        m.graphics.look.matrix = DEFAULT_MATRIX;
        Ok(())
    }),
    ("setmatrix", |m| {
        m.graphics.look.matrix = m.pop_matrix()?;
        Ok(())
    }),
    ("concat", |m| {
        let matrix = m.pop_matrix()?;
        change(m, &matrix);
        Ok(())
    }),
    ("translate", |m| {
        make(m, |m| {
            let [x, y] = m.pop_numbers()?;
            Ok(Transform::new(1.0, 0.0, 0.0, 1.0, x, y))
        })
    }),
    ("scale", |m| {
        make(m, |m| {
            let [x, y] = m.pop_numbers()?;
            Ok(Transform::new(x, 0.0, 0.0, y, 0.0, 0.0))
        })
    }),
    ("rotate", |m| {
        make(m, |m| {
            let [angle] = m.pop_numbers()?;
            let (sin, cos) = turned(angle);
            Ok(Transform::new(cos, sin, -sin, cos, 0.0, 0.0))
        })
    }),
    ("concatmatrix", |m| {
        let to = m.pop_array(Access::Unlimited)?;
        let (second, first) = (m.pop_matrix()?, m.pop_matrix()?);
        m.write_matrix(to, &first.then(&second))?;
        m.push(Object::array(to))
    }),
    ("invertmatrix", |m| {
        let to = m.pop_array(Access::Unlimited)?;
        let inverse = m.pop_matrix()?.invert().ok_or(Error::UndefinedResult)?;
        m.write_matrix(to, &inverse)?;
        m.push(Object::array(to))
    }),
    ("transform", |m| apply(m, false, false)),
    ("dtransform", |m| apply(m, true, false)),
    ("itransform", |m| apply(m, false, true)),
    ("idtransform", |m| apply(m, true, true)),
];

/// The numbers of a matrix.
const ENTRIES: u32 = 6;

/// The sine and cosine of `angle` in degrees; exact for quarter turns, so that what is level stays level.
pub(super) fn turned(angle: f64) -> (f64, f64) {
    let around = angle.rem_euclid(360.0);
    for (quarter, values) in
        [(0.0, (0.0, 1.0)), (90.0, (1.0, 0.0)), (180.0, (0.0, -1.0)), (270.0, (-1.0, 0.0))]
    {
        if around.total_cmp(&quarter).is_eq() {
            return values;
        }
    }
    around.to_radians().sin_cos()
}

/// Has the current matrix begin with `matrix`.
fn change(m: &mut Machine<'_>, matrix: &Transform) {
    m.graphics.look.matrix = matrix.then(&m.graphics.look.matrix);
}

fn fill_in(m: &mut Machine<'_>, with: fn(&Graphics<'_>) -> Transform) -> Done {
    let to = m.pop_array(Access::Unlimited)?;
    let matrix = with(&m.graphics);
    m.write_matrix(to, &matrix)?;
    m.push(Object::array(to))
}

/// With an array on top the matrix goes there, and otherwise into the current one.
fn make(m: &mut Machine<'_>, made: fn(&mut Machine<'_>) -> Result<Transform, Error>) -> Done {
    if matches!(m.operands.peek(0)?, Object::Array { .. }) {
        let to = m.pop_array(Access::Unlimited)?;
        let matrix = made(m)?;
        m.write_matrix(to, &matrix)?;
        return m.push(Object::array(to));
    }
    let matrix = made(m)?;
    change(m, &matrix);
    Ok(())
}

/// Puts a point, or a distance, through the current matrix or one on top, or its inverse.
fn apply(m: &mut Machine<'_>, is_distance: bool, back: bool) -> Done {
    let given = matches!(m.operands.peek(0)?, Object::Array { .. });
    let mut matrix = if given { m.pop_matrix()? } else { m.graphics.look.matrix };
    let [x, y] = m.pop_numbers()?;
    if back {
        matrix = matrix.invert().ok_or(Error::UndefinedResult)?;
    }
    if is_distance {
        (matrix.e, matrix.f) = (0.0, 0.0);
    }
    m.push_point(matrix.apply(Point::new(x, y)))
}

impl Machine<'_> {
    /// The top `N` operands, all numbers, in the order they were pushed.
    pub(crate) fn pop_numbers<const N: usize>(&mut self) -> Result<[f64; N], Error> {
        let mut values = [0.0; N];
        for slot in values.iter_mut().rev() {
            *slot = f64::from(self.pop_number()?);
        }
        Ok(values)
    }

    pub(crate) fn push_real(&mut self, value: f64) -> Done {
        let value = finite(number::single(value))?;
        self.push(value)
    }

    pub(crate) fn push_point(&mut self, p: Point) -> Done {
        self.push_real(p.x)?;
        self.push_real(p.y)
    }

    pub(crate) fn pop_matrix(&mut self) -> Result<Transform, Error> {
        let part = self.pop_array(Access::ReadOnly)?;
        if part.len() != ENTRIES {
            return Err(Error::RangeCheck);
        }
        let mut entries = [0.0; 6];
        for (slot, object) in entries.iter_mut().zip(self.memory.items(part)) {
            *slot = f64::from(object.number().ok_or(Error::TypeCheck)?);
        }
        let [xx, xy, yx, yy, x, y] = entries;
        Ok(Transform::new(xx, xy, yx, yy, x, y))
    }

    pub(crate) fn write_matrix(&mut self, to: Part, matrix: &Transform) -> Done {
        if to.len() != ENTRIES {
            return Err(Error::RangeCheck.into());
        }
        let entries = [matrix.a, matrix.b, matrix.c, matrix.d, matrix.e, matrix.f];
        for (index, value) in (0u32..).zip(entries) {
            let value = finite(number::single(value))?;
            self.memory.set_item(to, index, value)?;
        }
        Ok(())
    }

    /// From dots back to user space.
    pub(crate) fn inverse(&self) -> Result<Transform, Error> {
        self.graphics.look.matrix.invert().ok_or(Error::UndefinedResult)
    }

    /// Has geometry worked out within what this page may still cost, and charges what it took. The units are the same: about
    /// a nanosecond.
    pub(crate) fn geometry<T>(
        &mut self,
        work: impl FnOnce(&Graphics<'_>, &mut Budget) -> Result<T, Exhausted>,
    ) -> Result<T, Halt> {
        let most = self.work_left();
        let mut budget = Budget::new(most);
        let outcome = work(&self.graphics, &mut budget);
        self.charge(most.saturating_sub(budget.remaining()))?;
        // With work to spare it was the size of what came out.
        Ok(outcome.map_err(|Exhausted| Error::LimitCheck)?)
    }
}
