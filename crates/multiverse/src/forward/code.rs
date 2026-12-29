//! The relay code: a value that is computed from everything that decides what
//! the installed relay does, so mxv asks for a new install only when one of
//! those inputs changed.
//!
//! mxv and `mxv-forward` both hold [`RELAY_CODE`]. `mxv-forward code` prints
//! it, and mxv runs the installed copy with that word and compares the answer
//! with its own value.

use std::path::Path;
use std::time::Duration;

use crate::process::{Ran, run_command};

#[cfg(test)]
mod tests;

/// The SHA-256 of the relay's inputs: its source, the versions of its
/// dependencies, the Rust version and the release profile. The test
/// `the_relay_code_is_the_digest_of_its_inputs` in
/// `crates/multiverse/tests/forward_code.rs` lists them, and fails with the
/// value to write here when one of them changed.
pub const RELAY_CODE: &str = "8475b8e0f379117f5f9cd4c4b9b6d014236316ba13cfe965e0869f086e103121";

/// How long the installed relay may take to print its relay code.
const ANSWER_WAIT: Duration = Duration::from_secs(5);

/// Reports whether `program`, an installed `mxv-forward`, has the relay code
/// of this mxv: `program code` exits with 0 within [`ANSWER_WAIT`] and prints
/// exactly [`RELAY_CODE`] and a newline. A program that gives another answer,
/// or none, is not current, so a relay that mxv cannot ask counts as out of
/// date.
pub(crate) fn is_current(program: &Path) -> bool {
    let words = [program.display().to_string(), "code".to_owned()];
    matches!(
        run_command(&words, Path::new("/"), ANSWER_WAIT, true),
        Ran::Exited { success: true, stdout } if stdout == format!("{RELAY_CODE}\n").as_bytes()
    )
}
