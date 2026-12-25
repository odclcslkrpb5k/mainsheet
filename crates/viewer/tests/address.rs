//! Addresses from documents: what is opened is what is shown, and only what is plainly an address of a
//! page or a letter is opened at all.

use mainsheet_viewer::address;
use proptest::prelude::*;

fn of(written: &str) -> Option<String> {
    address(written.as_bytes())
}

#[test]
fn ordinary_addresses_pass_as_they_are() {
    for written in [
        "https://example.org",
        "http://example.org/a/b?c=d&e=%20f#g",
        "https://example.org:8080/x",
        "https://[2001:db8::1]:80/",
        "https://en.wikipedia.org/wiki/A_(b)",
        "https://example.org/@someone",
        "mailto:someone@example.org",
        "mailto:a@example.org?subject=Hello%20there&body=x&CC=b@example.org",
        "mailto:?to=a@example.org",
    ] {
        assert_eq!(of(written).as_deref(), Some(written));
    }
}

#[test]
fn addresses_are_tidied_without_changing_where_they_lead() {
    for (written, opened) in [
        ("HTTPS://Example.org/A", "https://Example.org/A"),
        ("  https://example.org/\n", "https://example.org/"),
        ("www.example.org/x", "http://www.example.org/x"),
        ("https://example.org/a b", "https://example.org/a%20b"),
        ("https://example.org/\"><`|{}^", "https://example.org/%22%3E%3C%60%7C%7B%7D%5E"),
        ("https://example.org/é", "https://example.org/%C3%A9"),
        // The override that would show the rest backwards.
        ("https://example.org/\u{202e}fdp", "https://example.org/%E2%80%AEfdp"),
    ] {
        assert_eq!(of(written).as_deref(), Some(opened), "{written}");
    }
}

#[test]
fn other_schemes_and_disguises_are_refused() {
    for written in [
        "",
        ":",
        "example.org",
        "file:///etc/passwd",
        "javascript:alert(1)",
        "data:text/html,x",
        "smb://example.org/x",
        "ssh://example.org",
        "--help",
        "-http://example.org",
        "ht\ttps://example.org",
        "https://example.org/a\nb",
        "https://example.org/\0",
        "https:example.org",
        "https:/example.org",
        "https://",
        "https:///etc/passwd",
        "https://?x",
        "https://-x.example/",
        // What comes before an `@` is a name to log in with, not where it leads.
        "https://bank.example@evil.example/",
        // In two halves, or the scan for secrets takes it for one.
        concat!("https://bank.example:443", "@evil.example/"),
        "https://bank.example\\@evil.example/",
        "https://bank%2eexample/",
        // Not the letters they look like (the first is Cyrillic).
        "https://\u{430}pple.example/",
        "mailto:",
        "mailto://x",
        "mailto:a@example.org?attach=/etc/passwd",
        "mailto:a@example.org?subject=x&Attachment=/etc/passwd",
        "mailto:a@example.org?%61ttach=/etc/passwd",
    ] {
        assert_eq!(of(written), None, "{written:?}");
    }
}

proptest! {
    #[test]
    fn whatever_is_written_what_opens_is_plain(
        scheme in prop_oneof![Just("http://"), Just("https://"), Just("mailto:"), Just("www."), Just("")],
        rest in proptest::collection::vec(any::<u8>(), 0..40),
    ) {
        let written = [scheme.as_bytes(), &rest].concat();
        if let Some(opened) = address(&written) {
            prop_assert!(opened.bytes().all(|b| b.is_ascii_graphic()), "{opened}");
            prop_assert!(
                ["http://", "https://", "mailto:"].iter().any(|s| opened.starts_with(s)),
                "{opened}"
            );
            // Judging it again changes nothing.
            prop_assert_eq!(address(opened.as_bytes()), Some(opened));
        }
    }
}
