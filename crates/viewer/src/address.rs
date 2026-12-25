//! Addresses that a document's links name, and the only ones that are followed. The bytes come from the
//! document by way of the helper, so both may be hostile: an address is taken apart here and refused
//! unless every part is as expected, and what is shown is, to the letter, what would be opened.

use std::fmt::Write as _;
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};

/// The program that opens an address the way the user's desktop does (xdg-utils).
const OPENER: &str = "xdg-open";

/// The parts of a message an address may fill in (RFC 6068). `attach`, which some mail programs take
/// for a file to send, is why the others are refused.
const MESSAGE_FIELDS: [&str; 5] = ["to", "cc", "bcc", "subject", "body"];

/// The characters an address is made of beside letters and digits (RFC 3986, with `%`).
const PUNCTUATION: &[u8] = b"-._~:/?#[]@!$&'()*+,;=%";

/// The address `written` in a document as it would be opened and shown: only printable ASCII, a
/// scheme of `http`, `https` or `mailto`. `None` for any other.
///
/// - A web address must name its host in letters, digits, `-`, `_`, `.`, a port or an IPv6 address.
///   One with a user's name before the host is refused (`https://bank.example@evil.example`), and so
///   is a host that is not ASCII, which could look like another.
/// - What no address may contain, as a space or a letter with an accent, is written as `%` and its
///   number. Control characters are refused.
#[must_use]
pub fn address(written: &[u8]) -> Option<String> {
    let written = written.trim_ascii();
    if written.iter().any(u8::is_ascii_control) {
        return None;
    }
    let mut clean = String::new();
    // The one form without a scheme that people write and everyone understands.
    if written.get(..4).is_some_and(|w| w.eq_ignore_ascii_case(b"www.")) {
        clean.push_str("http://");
    }
    for &byte in written {
        if byte.is_ascii_alphanumeric() || PUNCTUATION.contains(&byte) {
            clean.push(char::from(byte));
        } else if byte == b'\\' {
            // Browsers read it as `/`, so where the host ends would be a matter of opinion.
            return None;
        } else {
            // Writing to a string cannot fail.
            let _ignored = write!(clean, "%{byte:02X}");
        }
    }
    let (scheme, rest) = clean.split_once(':')?;
    let scheme = scheme.to_ascii_lowercase();
    let good = match scheme.as_str() {
        "http" | "https" => rest.strip_prefix("//").is_some_and(names_a_host),
        "mailto" => is_plain_message(rest),
        _ => false,
    };
    good.then(|| format!("{scheme}:{rest}"))
}

/// Whether what follows `//` begins with a host and nothing before it.
fn names_a_host(rest: &str) -> bool {
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    host.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '[')
        && host.chars().all(|c| c.is_ascii_alphanumeric() || "-_.:[]".contains(c))
}

/// Whether a `mailto:` address fills in nothing but [`MESSAGE_FIELDS`].
fn is_plain_message(rest: &str) -> bool {
    let (to, fields) = rest.split_once('?').unwrap_or((rest, ""));
    let known = |field: &str| {
        let name = field.split_once('=').map_or(field, |(name, _)| name);
        MESSAGE_FIELDS.iter().any(|f| f.eq_ignore_ascii_case(name))
    };
    let blank = to.is_empty() && fields.is_empty();
    !(blank || to.starts_with('/')) && (fields.is_empty() || fields.split('&').all(known))
}

/// Hands `address`, which [`address()`] made, to the desktop. Does not wait for what it starts.
///
/// # Errors
/// Why the program could not be started.
pub(crate) fn open(address: &str) -> Result<(), String> {
    let mut child = Command::new(OPENER)
        .arg(address)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        // Its own group: the browser stays when the viewer's terminal is interrupted.
        .process_group(0)
        .spawn()
        .map_err(|e| format!("{OPENER}: {e}"))?;
    // Waited for on the side, or it would stay as a zombie until the viewer ends.
    std::thread::spawn(move || child.wait());
    Ok(())
}
