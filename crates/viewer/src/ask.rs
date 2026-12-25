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
