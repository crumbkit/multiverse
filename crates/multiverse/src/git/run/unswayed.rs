//! Runs a git command whose answer decides whether an archive is deleted.

use super::{LOCAL_DEADLINE, MOST_OUTPUT_BYTES, command_in, finish};
use crate::backend::RefHolder;
use crate::error::Error;

/// Runs `args` in `holder` as [`run_in_holder`](super::run_in_holder) does,
/// with `input` on its standard input, in the repository of `holder` alone:
/// the caller's `GIT_DIR` and `GIT_COMMON_DIR` name no other one, and no graft
/// file gives a commit other parents than its own. The caller deletes what git
/// says `origin` holds, so the answer must be about that repository as it is.
pub(in crate::git) fn run_unswayed<'a>(
    holder: RefHolder<'_>,
    args: impl IntoIterator<Item = &'a str>,
    input: Option<Vec<u8>>,
    operation: &'static str,
) -> Result<String, Error> {
    let dir = holder.path();
    let mut command = command_in(dir);
    command
        .env_remove("GIT_DIR")
        .env_remove("GIT_COMMON_DIR")
        .env("GIT_GRAFT_FILE", "/dev/null");
    if let RefHolder::Mirror(_) = holder {
        command.arg("--git-dir=.");
    }
    command.args(args);
    finish(
        command,
        dir,
        input,
        operation,
        LOCAL_DEADLINE,
        MOST_OUTPUT_BYTES,
    )?
    .ok(operation, dir)
}
