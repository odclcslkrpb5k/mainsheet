//! Asking the user for a document's password, with `mainsheet-ask`: a program of its own, started only
//! when a document needs one, since a window with text takes a font reader and more (its own
//! documentation says why). The password comes back through a pipe.

use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};

use mainsheet_ipc::MAX_PASSWORD;

/// The program, beside the viewer's own.
pub(crate) const PROGRAM: &str = "mainsheet-ask";

/// Its exit status when the user closed the window without a password.
const CLOSED: i32 = 1;

/// Names the program that makes Chinese, Japanese and much else of the keys: GTK's variable, which the toolkit goes by first. Where
/// one is set up a window connects to it, over the session's bus, as it opens. No key of a password would be sent there, but a window
/// that asks for nothing else has no use for the line either: with a name that none has, it opens none.
const INPUT_METHOD: &str = "GTK_IM_MODULE";
const NO_INPUT_METHOD: &str = "none";

/// A password, which nothing that prints may show.
#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct Password(Vec<u8>);

impl Password {
    pub(crate) fn bytes(&self) -> &[u8] {
        &self.0
    }
}

impl std::fmt::Debug for Password {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Password")
    }
}

/// Asks for the password of the document `name`; `again` when the last one did not open it. `None`
/// when the user would rather not.
///
/// # Errors
/// Why nobody could be asked.
pub(crate) fn password(
    program: &Path,
    name: &str,
    again: bool,
) -> Result<Option<Password>, String> {
    let failed = |e: std::io::Error| format!("cannot ask for it: {}: {e}", program.display());
    let mut child = Command::new(program)
        .args(["--parent", &std::process::id().to_string(), "--name", name])
        .args(again.then_some("--again"))
        .env(INPUT_METHOD, NO_INPUT_METHOD)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(failed)?;
    let mut said = Vec::new();
    let read = match child.stdout.take() {
        // One byte more than counts, so that a longer one is known for what it is.
        Some(out) => {
            let most = u64::try_from(MAX_PASSWORD).unwrap_or(u64::MAX).saturating_add(1);
            out.take(most).read_to_end(&mut said).map(|_| ())
        }
        None => Ok(()),
    };
    let status = child.wait().map_err(failed)?;
    read.map_err(failed)?;
    match status.code() {
        Some(0) => Ok(Some(Password(said))),
        Some(CLOSED) => Ok(None),
        _ => Err(format!("cannot ask for it: {} ended with {status}", program.display())),
    }
}
