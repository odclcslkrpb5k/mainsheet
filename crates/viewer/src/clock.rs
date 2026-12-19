//! The viewer's clock. The viewer owns every deadline (docs/plan.md §5); the render crates may
//! not read a clock at all, which is why `Instant` is banned workspace-wide and allowed here.

#[expect(clippy::disallowed_types, reason = "the trusted viewer keeps the helper's deadlines")]
pub(crate) type Instant = std::time::Instant;

/// `wait` from now.
#[must_use]
pub(crate) fn after(wait: std::time::Duration) -> Instant {
    let now = Instant::now();
    now.checked_add(wait).unwrap_or(now)
}

/// Milliseconds left until `by` (at least 1), or `None` once it has passed.
#[must_use]
pub(crate) fn remaining_ms(by: Instant) -> Option<i32> {
    let left = by.checked_duration_since(Instant::now())?;
    if left.is_zero() {
        return None;
    }
    Some(i32::try_from(left.as_millis()).unwrap_or(i32::MAX).max(1))
}
