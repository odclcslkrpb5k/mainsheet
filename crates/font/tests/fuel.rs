//! Fuel: what is spent is what is left to report (the interpreter charges the page budget from
//! it); errors say what happened.

use mainsheet_font::{Error, Fuel};

#[test]
fn fuel_reports_what_is_left_and_refuses_past_it() {
    let mut fuel = Fuel::new(10);
    assert_eq!(fuel.remaining(), 10);
    fuel.spend(3).unwrap_or_default();
    assert_eq!(fuel.remaining(), 7);
    assert_eq!(fuel.spend_usize(7), Ok(()));
    assert_eq!(fuel.remaining(), 0);
    assert_eq!(fuel.spend(1), Err(Error::Exhausted));
}

#[test]
fn errors_say_what_happened() {
    for (error, words) in [
        (Error::Truncated, "truncated"),
        (Error::Malformed, "malformed"),
        (Error::Unsupported, "does not handle"),
        (Error::TooDeep, "deeper"),
        (Error::Exhausted, "ran out"),
    ] {
        assert!(error.to_string().contains(words), "{error:?}: {error}");
    }
}
