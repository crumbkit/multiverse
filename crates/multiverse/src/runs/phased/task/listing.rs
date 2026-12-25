//! Asks mise for the tasks of a checkout and reads what it answers.
//!
//! mxv never trusts a mise config on the person's behalf. It gives mise no
//! `MISE_YES` and no `MISE_TRUSTED_CONFIG_PATHS`, and its standard input is
//! empty, so mise cannot ask. A config that mise refuses leaves its tasks
//! unknown to mxv, and mise's message reaches the person.
//!
//! These are the limits that this design accepts. Each says what it misses
//! and what would replace it.
//!
//! - `mise tasks ls --json` also lists the person's global tasks and those
//!   of parent directories, so a global task of a workspace with several
//!   checkouts needs `--repo`, because it is found in each of them. Reading
//!   each entry's `global` field would replace this, and mxv reads only
//!   `name`.
//! - A process that a mise config starts in the background and that keeps
//!   mise's pipes open outlives the listing. mxv reads mise's pipes for at
//!   most one second (`crumbkit_process::DRAIN_GRACE`) after mise exits,
//!   and reads the listing that mise printed by then. mxv does not end that
//!   process, because it did not start it.

use std::io;
use std::path::Path;
use std::process::ExitStatus;
use std::time::Duration;

use crumbkit_process::{Capture, OverLimit, RunError, RunOptions, Scope};
use secrecy::ExposeSecret;
use serde::Deserialize;

use crate::clock::deadline_in;
use crate::printable::in_quotes;
use crate::process::ran_to_its_end;
use crate::runs::Runs;

/// The program that lists and runs a checkout's mise tasks.
pub(super) const MISE: &str = "mise";

/// How long mise may take to list a checkout's tasks. When it passes, mxv
/// ends mise and treats the listing as refused.
const LIST_WAIT: Duration = Duration::from_secs(30);

/// The most bytes of mise's listing that mxv reads. A longer listing does
/// not parse and counts as refused.
const MOST_LISTING_BYTES: u64 = 4 * 1024 * 1024;

/// The most bytes of mise's refusal that mxv keeps.
const MOST_MESSAGE_BYTES: u64 = 4 * 1024;

/// The name of a mise task, which may hold `:`, as `lint:fix` does. It is
/// one that mise listed, or one that a person typed to compare with those.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct MiseTaskName(String);

impl MiseTaskName {
    /// Returns the name `text`, or `None` when it is empty, holds a space
    /// or a control character, or starts with `-`, which `mise run` would
    /// read as a flag.
    #[must_use]
    pub fn new(text: &str) -> Option<Self> {
        let usable = !text.is_empty()
            && !text.starts_with('-')
            && !text
                .chars()
                .any(|character| character.is_whitespace() || character.is_control());
        usable.then(|| Self(text.to_owned()))
    }

    /// Returns the name as text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for MiseTaskName {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// What `mise tasks ls --json` answered in a checkout.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MiseListing {
    /// mise listed these tasks.
    Listed(Vec<MiseTaskName>),
    /// mise is not installed, or the checkout's directory is gone.
    Missing,
    /// mise refused, or answered something that mxv cannot read.
    Refused {
        /// What mise wrote, or why mxv could not read its answer.
        message: String,
    },
}

/// One entry of mise's listing. mxv reads only the name, and ignores every
/// other field.
#[derive(Deserialize)]
struct Listed {
    /// The task's name.
    name: String,
}

/// Returns the listing that mise answered with the exit status `status`,
/// standard output `stdout` and standard error `stderr`.
pub(super) fn listing(status: ExitStatus, stdout: &[u8], stderr: &[u8]) -> MiseListing {
    if !status.success() {
        return MiseListing::Refused {
            message: in_quotes(String::from_utf8_lossy(stderr).trim()),
        };
    }
    match serde_json::from_slice::<Vec<Listed>>(stdout) {
        Ok(listed) => MiseListing::Listed(
            listed
                .iter()
                .filter_map(|entry| MiseTaskName::new(&entry.name))
                .collect(),
        ),
        Err(error) => MiseListing::Refused {
            message: format!(
                "mxv cannot read what `mise tasks ls --json` printed: {}",
                in_quotes(&error)
            ),
        },
    }
}

/// Returns what `command`, a `mise tasks ls --json`, answers within `wait`.
///
/// mise stays in mxv's process group and is killed alone when `wait`
/// passes. Each stream keeps its first bytes and reads the rest into
/// nothing, so mise never blocks on a full pipe. Once mise exits, a process
/// that holds its pipes open holds mxv for at most
/// [`crumbkit_process::DRAIN_GRACE`], and mxv reads what mise printed.
pub(super) fn listing_within(command: std::process::Command, wait: Duration) -> MiseListing {
    let kept = |most: u64| {
        Capture::whole(usize::try_from(most).unwrap_or(usize::MAX)).over(OverLimit::Sink)
    };
    let options = RunOptions::new()
        .stdout(kept(MOST_LISTING_BYTES))
        .stderr(kept(MOST_MESSAGE_BYTES))
        .scope(Scope::Child)
        .deadline(deadline_in(wait));
    let late = || MiseListing::Refused {
        message: format!(
            "mise did not list the tasks within {} seconds",
            wait.as_secs()
        ),
    };
    #[expect(
        clippy::disallowed_methods,
        reason = "crates/multiverse/src/runs/phased/task/listing.rs starts mise to list a checkout's tasks, and owns its deadline and cleanup (PROC-1)"
    )]
    let ran = crumbkit_process::run(command, &options);
    let finished = match ran {
        Ok(finished) => finished,
        Err(RunError::Start(error)) if error.kind() == io::ErrorKind::NotFound => {
            return MiseListing::Missing;
        }
        Err(RunError::Start(error)) => {
            return MiseListing::Refused {
                message: format!("mxv cannot start mise: {error}"),
            };
        }
        Err(_) => return late(),
    };
    let Some(status) = ran_to_its_end(&finished) else {
        return late();
    };
    let (stdout, stderr) = finished.into_output();
    listing(status, stdout.bytes(), stderr.bytes())
}

impl Runs {
    /// Asks mise for the tasks of `checkout`, with the variables that a
    /// task receives from mxv's own environment and no terminal.
    #[must_use]
    pub fn mise_tasks(&self, checkout: &Path) -> MiseListing {
        #[expect(
            clippy::disallowed_methods,
            reason = "crates/multiverse/src/runs/phased/task/listing.rs starts mise to list a checkout's tasks, and owns its deadline and cleanup (PROC-1)"
        )]
        let mut command = std::process::Command::new(MISE);
        command
            .args(["tasks", "ls", "--json"])
            .current_dir(checkout)
            .env_clear()
            .envs(self.caller.inherited())
            .envs(
                self.caller
                    .passed()
                    .map(|(name, value)| (name.as_str(), value.expose_secret())),
            );
        listing_within(command, LIST_WAIT)
    }
}
