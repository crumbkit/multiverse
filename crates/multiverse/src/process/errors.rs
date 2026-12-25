//! The run of a program whose standard error mxv reads, such as the
//! `initdb --show` that prints where a PostgreSQL keeps its files.

use std::path::Path;
use std::process::Command;
use std::time::Duration;

use crumbkit_process::{Capture, OverLimit, RunOptions, Scope};

use super::{MOST_KEPT_BYTES, ran_to_its_end};
use crate::clock::deadline_in;

/// Runs `words` as [`super::run_command_in`] does, with only the variables
/// of `env`, and returns the first 64 KiB of its standard error. Its
/// standard output is discarded. It returns `None` when the program could
/// not be started, exited with another code than 0, or was still running
/// after `deadline`.
pub(crate) fn read_errors(
    words: &[String],
    dir: &Path,
    env: &[(String, String)],
    deadline: Duration,
) -> Option<Vec<u8>> {
    let (program, arguments) = words.split_first()?;
    #[expect(
        clippy::disallowed_methods,
        reason = "crates/multiverse/src/process.rs and its modules start the programs other than git (PROC-1)"
    )]
    let mut command = Command::new(program);
    command
        .args(arguments)
        .current_dir(dir)
        .env_clear()
        .envs(env.iter().map(|(name, value)| (name, value)));
    let options = RunOptions::new()
        .stdout(Capture::discard())
        .stderr(Capture::whole(MOST_KEPT_BYTES).over(OverLimit::Sink))
        .scope(Scope::Child)
        .deadline(deadline_in(deadline));
    #[expect(
        clippy::disallowed_methods,
        reason = "crates/multiverse/src/process.rs and its modules start the programs other than git (PROC-1)"
    )]
    let finished = crumbkit_process::run(command, &options).ok()?;
    ran_to_its_end(&finished)?
        .success()
        .then(|| finished.into_output().1.into_bytes())
}
