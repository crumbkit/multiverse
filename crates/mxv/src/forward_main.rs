//! The `mxv-forward` binary: the relay that launchd starts for each of the
//! forwarder's jobs, the install and uninstall that `mxv proxy forward` runs
//! as root through sudo, and `code`, which prints the relay code that mxv
//! compares with its own. The multiverse library's `forward` module holds
//! them all.

use std::ffi::OsString;
use std::process::ExitCode;

/// Reads the words and `SUDO_UID`, runs the command and returns its exit
/// status, so destructors run before the process ends (BASE-7). It reads
/// no other variable, because a root program must not take paths or
/// programs from an environment that its caller chose.
fn main() -> ExitCode {
    let words: Vec<OsString> = std::env::args_os().skip(1).collect();
    #[expect(
        clippy::disallowed_methods,
        reason = "crates/mxv/src/forward_main.rs reads only SUDO_UID, once, which sudo sets to the caller's uid"
    )]
    let sudo_uid = std::env::var_os("SUDO_UID");
    #[expect(
        clippy::disallowed_methods,
        reason = "mxv-forward prints only its relay code and why it failed, and has no document for crumbkit to print"
    )]
    let (mut output, mut errors) = (std::io::stdout(), std::io::stderr());
    ExitCode::from(multiverse::forward::run(
        &words,
        sudo_uid,
        &mut output,
        &mut errors,
    ))
}
