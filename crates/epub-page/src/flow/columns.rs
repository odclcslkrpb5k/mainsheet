//! How wide the columns of a table are (CSS Tables 3 §3.8 to §3.10, and where that leaves something open, as Chrome has it:
//! docs/plan-epub.md §13).

/// A column, or a cell: how narrow it can be, how wide it would like to be, and what is said of it. All in parts of a pixel.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(super) struct Column {
    pub(super) least: i64,
    pub(super) most: i64,
    pub(super) percent: Option<f64>,
    /// A length is stated for it: then that is its greatest width, whatever other cells would like.
    pub(super) is_fixed: bool,
}

/// A cell that goes over more than one column.
#[derive(Debug, Clone, Copy)]
pub(super) struct Span {
    pub(super) first: usize,
    pub(super) count: usize,
    pub(super) wants: Column,
}

/// A whole number of parts.
fn whole(parts: f64) -> i64 {
    /// More than any table has, and far less than an `i64` has room for.
    const MOST: f64 = 1e15;
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "held to less than an `i64`"
    )]
    let whole = parts.clamp(-MOST, MOST).round() as i64;
    whole
}

/// A number of parts, to reckon with.
fn real(parts: i64) -> f64 {
    #[expect(
        clippy::as_conversions,
        clippy::cast_precision_loss,
        reason = "no table has so many parts"
    )]
    let real = parts as f64;
    real
}

fn sum(widths: &[i64]) -> i64 {
    widths.iter().fold(0, |all, width| all.saturating_add(*width))
}

/// Gives each of some columns its part of a width, by weights. What rounding leaves goes to the last that has a weight.
fn spread(widths: &mut [i64], over: i64, weights: &[f64]) -> bool {
    let all: f64 = weights.iter().sum();
    if all <= 0.0 {
        return false;
    }
    let (mut given, mut done) = (0, 0.0);
    for (width, weight) in widths.iter_mut().zip(weights) {
        done += weight;
        let until = whole(real(over) * done / all);
        *width = width.saturating_add(until.saturating_sub(given));
        given = until;
    }
    true
}

/// The widths of columns that together are to be so wide, but none less than it can be.
pub(super) fn share(total: i64, columns: &[Column]) -> Vec<i64> {
    // What the columns are, from the narrowest way to the widest: those with percent go to theirs first, then those with a length to
    // that, then all others to their greatest.
    let guess = |step: u8| -> Vec<i64> {
        let of = |column: &Column| match column.percent {
            Some(percent) if step > 0 => column.least.max(whole(real(total) * percent / 100.0)),
            None if step > 2 || (step == 2 && column.is_fixed) => column.most,
            Some(_) | None => column.least,
        };
        columns.iter().map(of).collect()
    };
    let mut before = guess(0);
    if total <= sum(&before) {
        return before;
    }
    for step in 1..=3 {
        let next = guess(step);
        if total < sum(&next) {
            // Between the two.
            let more: Vec<f64> = next
                .iter()
                .zip(&before)
                .map(|(next, old)| real(next.saturating_sub(*old)))
                .collect();
            let over = total.saturating_sub(sum(&before));
            spread(&mut before, over, &more);
            return before;
        }
        before = next;
    }
    // More than all of them want.
    let over = total.saturating_sub(sum(&before));
    let free = |column: &Column| column.percent.is_none() && !column.is_fixed;
    let weigh = |of: &dyn Fn(&Column) -> f64| -> Vec<f64> { columns.iter().map(of).collect() };
    let by_most = |column: &Column| if free(column) { real(column.most) } else { 0.0 };
    if spread(&mut before, over, &weigh(&by_most)) {
        return before;
    }
    let has_fixed = columns.iter().any(|column| column.percent.is_none() && column.is_fixed);
    let evenly = |column: &Column| if free(column) { 1.0 } else { 0.0 };
    if !has_fixed && spread(&mut before, over, &weigh(&evenly)) {
        return before;
    }
    let fixed = |column: &Column| {
        if column.percent.is_none() && column.is_fixed { real(column.most) } else { 0.0 }
    };
    if !spread(&mut before, over, &weigh(&fixed))
        && !spread(&mut before, over, &weigh(&|column| column.percent.unwrap_or(0.0)))
    {
        spread(&mut before, over, &weigh(&|_| 1.0));
    }
    before
}

/// Finishes columns that cells of one column each were put in: percent are held to a hundred, and cells that go over several ask for
/// their width, the narrowest spans first. `spacing` is between two columns.
pub(super) fn settle(columns: &mut [Column], spans: &mut [Span], spacing: i64) {
    let mut all = 0.0;
    for column in &mut *columns {
        column.most = column.most.max(column.least);
        if let Some(percent) = &mut column.percent {
            *percent = percent.min(100.0 - all);
            all += *percent;
        }
    }
    paranoid_unicode::sort(spans, |a, b| a.count <= b.count);
    for Span { first, count, wants } in spans.iter().copied() {
        let taken: f64 = columns.iter().filter_map(|column| column.percent).sum();
        let Some(part) = columns.get_mut(first..first.saturating_add(count)) else { continue };
        if let Some(percent) = wants.percent {
            let own: f64 = part.iter().filter_map(|column| column.percent).sum();
            let more = (percent - own).min(100.0 - taken);
            let rest = || part.iter().filter(|column| column.percent.is_none());
            let (most, number) =
                (rest().map(|column| real(column.most)).sum::<f64>(), rest().count());
            let number = u32::try_from(number).map_or(1.0, f64::from);
            if more > 0.0 {
                for column in part.iter_mut().filter(|column| column.percent.is_none()) {
                    let weight = if most > 0.0 { real(column.most) / most } else { 1.0 / number };
                    column.percent = Some(more * weight);
                }
            }
        }
        let gaps =
            spacing.saturating_mul(i64::try_from(count.saturating_sub(1)).unwrap_or(i64::MAX));
        let least = share(wants.least.saturating_sub(gaps).max(0), part);
        let most = share(wants.most.saturating_sub(gaps).max(0), part);
        for ((column, least), most) in part.iter_mut().zip(least).zip(most) {
            column.least = column.least.max(least);
            column.most = column.most.max(most).max(column.least);
        }
    }
}

/// How narrow all columns together can be, and how wide they would like to be: so wide that percent are what they say.
pub(super) fn wants(columns: &[Column]) -> (i64, i64) {
    /// As wide as it gets, if columns without percent stand beside a hundred percent.
    const WIDE: f64 = 64e6;
    let least = columns.iter().fold(0i64, |all, column| all.saturating_add(column.least));
    let most = columns.iter().fold(0i64, |all, column| all.saturating_add(column.most));
    let percent: f64 = columns.iter().filter_map(|column| column.percent).sum();
    if percent <= 0.0 {
        return (least, most);
    }
    let rest: f64 = columns
        .iter()
        .filter(|column| column.percent.is_none())
        .map(|column| real(column.most))
        .sum();
    let rest = if rest <= 0.0 {
        0.0
    } else if percent < 100.0 {
        rest * 100.0 / (100.0 - percent)
    } else {
        WIDE
    };
    let of = |column: &Column| {
        let percent = column.percent?;
        Some(if percent > 0.0 {
            real(column.most) * 100.0 / percent
        } else if column.most > 0 {
            WIDE
        } else {
            0.0
        })
    };
    (least, most.max(whole(columns.iter().filter_map(of).fold(rest, f64::max))))
}
