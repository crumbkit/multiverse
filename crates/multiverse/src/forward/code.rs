//! The relay code: a value that is computed from the inputs of the installed
//! relay, so mxv asks for a new install when one of them changed and not after
//! every release.
//!
//! mxv and `mxv-forward` both hold [`RELAY_CODE`]. `mxv-forward code` prints
//! it, and mxv runs the installed copy with that word and compares the answer
//! with its own value.

use std::path::Path;
use std::time::Duration;

use crate::process::{Ran, run_command};

#[cfg(test)]
mod tests;

/// The SHA-256 of the relay's inputs: its source, the source of the install,
/// the name, version, source and checksum of each dependency, the Rust
/// version, the release profile and `REVISION`, a number that a person raises
/// to ask everyone to install again. The test
/// `the_relay_code_is_the_digest_of_its_inputs` in
/// `crates/multiverse/tests/forward_code.rs` lists them, and fails with the
/// value to write here when one of them changed.
pub const RELAY_CODE: &str = "ecd47d691d7001f7338c3b21d7326b110d6f6fea2b13661149c2f7c7efdd074c";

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
