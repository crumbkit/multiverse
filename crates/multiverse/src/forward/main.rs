//! The command line of `mxv-forward`, which takes no options beyond its
//! commands' own, reads no configuration and prints only its relay code and
//! why it failed.

use std::ffi::OsString;
use std::io::Write;
use std::path::PathBuf;

use crate::printable::in_quotes;
use crate::store;

use super::code::RELAY_CODE;
use super::install::{self, Layout, Request};
use super::relay;

/// The usage line that a call with other words prints.
const USAGE: &str =
    "usage: mxv-forward relay --socket <path> | install --state <dir> | uninstall | code";

/// Runs `mxv-forward` with `words`, the words after the program's name, and
/// `sudo_uid`, the value of `SUDO_UID`. It writes the relay code that `code`
/// asks for to `output` and why it failed to `errors`, and returns the exit
/// status: 0 when it succeeded, 1 when it failed and 2 for words it does not
/// know.
pub fn run(
    words: &[OsString],
    sudo_uid: Option<OsString>,
    output: &mut dyn Write,
    errors: &mut dyn Write,
) -> u8 {
    let euid = rustix::process::geteuid().as_raw();
    let text: Vec<&str> = words
        .iter()
        .map(|word| word.to_str().unwrap_or(""))
        .collect();
    let outcome = match text.as_slice() {
        ["relay", "--socket", _] => {
            let socket = PathBuf::from(words.get(2).cloned().unwrap_or_default());
            relay::stdin_listener()
                .map_err(|error| relay::RelayError::NotListener(error).to_string())
                .and_then(|listener| {
                    relay::run(euid, &socket, &listener).map_err(|error| error.to_string())
                })
        }
        ["install", "--state", _] => {
            let state = PathBuf::from(words.get(2).cloned().unwrap_or_default());
            own_bytes().and_then(|program| {
                let request = Request {
                    euid,
                    sudo_uid: sudo_uid.map(|value| value.to_string_lossy().into_owned()),
                    state,
                    program,
                };
                install::install(&Layout::system(), &request)
                    .map(|_| ())
                    .map_err(|error| error.to_string())
            })
        }
        ["uninstall"] => {
            install::uninstall(&Layout::system(), euid).map_err(|error| error.to_string())
        }
        ["code"] => writeln!(output, "{RELAY_CODE}")
            .and_then(|()| output.flush())
            .map_err(|error| error.to_string()),
        _ => {
            let _ = writeln!(errors, "{USAGE}");
            return 2;
        }
    };
    match outcome {
        Ok(()) => 0,
        Err(message) => {
            let _ = writeln!(errors, "mxv-forward: {message}");
            1
        }
    }
}

/// Returns the bytes of this program, read once, which install writes as
/// the installed copy.
fn own_bytes() -> Result<Vec<u8>, String> {
    let path = std::env::current_exe().map_err(|error| error.to_string())?;
    store::read(&path).map_err(|error| format!("{}: {error}", in_quotes(&path.display())))
}
