//! The failures of the grant of wider permissions: the refusal of `mxv up`
//! and `mxv restart`, which [`RunFailure::PermissionsNotGranted`] holds,
//! the failures of `mxv grant`, which grants many repositories at one
//! yes, and the failure of `mxv revoke`.

use std::fmt;
use std::path::PathBuf;

use crumbkit::{Call, Code, Failure, Field, FieldValue, Recovery, Then};

use super::unfinished::{Partly, list_left, parts};
use super::{PERMISSIONS_NOT_GRANTED, RunFailure, SECRET_NOT_GRANTED};
use crate::caller::grant_allows;
use crate::failures::{GRANTS_BUSY, shown};
use crate::grants::{Asked, in_quotes};
use crate::processes::before_builds::wanted;
use crate::question::seen;

/// The command that a person runs to grant what units ask for: the `mxv up`
/// or `mxv restart` of the caller.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Start<'a> {
    /// The units that the caller named, or none for all of them.
    pub(crate) units: &'a [String],
    /// Whether the caller ran `mxv restart`.
    pub(crate) restart: bool,
}

/// What the units of a refused command need and no person granted.
#[derive(Debug)]
pub(crate) struct Lacking {
    /// One sentence for each unit that asks for more permissions, in plain
    /// words.
    pub(crate) asks: Vec<String>,
    /// One text for each secret of the same units that no person approved
    /// either, with the unit, the variable and where the value comes from.
    pub(crate) secrets: Vec<String>,
}

impl RunFailure {
    /// Returns the failure of the workspace `workspace`, whose units ask
    /// for what `ask` names, which no person granted, and read what `secrets`
    /// names, which no person approved either. `declined` says that
    /// a person at a terminal answered something other than yes, and
    /// `start` is the command that asks again.
    pub(crate) fn not_granted(
        workspace: &str,
        ask: &multiverse::PermissionAsk,
        secrets: Option<&multiverse::SecretAsk>,
        declined: bool,
        start: Start<'_>,
    ) -> Self {
        Self::PermissionsNotGranted {
            workspace: workspace.to_owned(),
            repository: ask.repository().to_owned(),
            paths: ask.paths().to_vec(),
            lacking: Box::new(Lacking {
                asks: ask.growth().sentences(),
                secrets: secrets
                    .into_iter()
                    .flat_map(multiverse::SecretAsk::secrets)
                    .map(|asked| format!("{} reads {}", asked.consumer, wanted(asked)))
                    .collect(),
            }),
            declined,
            units: start.units.to_vec(),
            restart: start.restart,
        }
    }
}

/// Writes the message of [`RunFailure::PermissionsNotGranted`].
pub(super) fn fmt_not_granted(
    formatter: &mut fmt::Formatter<'_>,
    repository: &str,
    paths: &[PathBuf],
    Lacking { asks, secrets }: &Lacking,
    declined: bool,
) -> fmt::Result {
    let repository = in_quotes(repository);
    let paths: Vec<String> = paths.iter().map(|path| seen(path)).collect();
    if declined {
        write!(
            formatter,
            "the answer was not yes, so mxv granted nothing to the repository {repository} ({}) and started, stopped and ran nothing",
            paths.join(", ")
        )
    } else {
        write!(
            formatter,
            "the repository {repository} ({}) asks for permissions that no person has granted, so mxv started, stopped and ran nothing: {}",
            paths.join(", "),
            crate::question::joined(asks, "; ")
        )?;
        if secrets.is_empty() {
            return Ok(());
        }
        write!(
            formatter,
            "; no person approved these secrets either: {}",
            crate::question::joined(secrets, "; ")
        )
    }
}

/// The workspaces that a run of `mxv grant` named, which its recovery runs
/// again: every live workspace, or the named ones.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum GrantCall {
    /// `mxv grant --all`.
    All,
    /// `mxv grant <workspace>...`.
    Named(Vec<String>),
}

impl GrantCall {
    /// Returns the command that a person runs at a terminal.
    fn call(&self) -> Call {
        match self {
            Self::All => Call::new(&["grant"]).flag("all"),
            Self::Named(names) => names.iter().fold(Call::new(&["grant"]), |call, name| {
                call.value("workspaces", name)
            }),
        }
    }
}

/// A failure of `mxv grant`. Each one leaves every repository that it
/// names without the grant it asked for.
#[derive(Debug)]
pub(crate) enum GrantFailure {
    /// No person can answer, because standard input or standard error is
    /// no terminal or the run has `--no-input`, so mxv asked nothing and
    /// wrote nothing.
    NeedsPerson {
        /// The repositories that wait, by name.
        repositories: Vec<String>,
        /// What they wait for.
        asked: Asked,
        /// The command that a person runs.
        call: GrantCall,
    },
    /// The person answered something other than yes, so mxv wrote nothing.
    Declined {
        /// The repositories that the question listed, by name.
        repositories: Vec<String>,
        /// What the question asked for.
        asked: Asked,
        /// The command that a person runs.
        call: GrantCall,
    },
    /// Another grant held the lock of one repository's permission grant or
    /// secret grant for the whole lock wait, so mxv wrote the grants before it
    /// and none from it on.
    Busy {
        /// The repositories whose grants mxv wrote.
        granted: Vec<String>,
        /// The repositories that mxv did not grant all that they wait for, the
        /// busy one first.
        left: Vec<String>,
        /// What was granted of the busy one.
        first: Partly,
        /// The lock file that another grant held.
        path: PathBuf,
        /// The command that a person runs.
        call: GrantCall,
    },
}

/// Returns `repositories` joined by commas, each with its control
/// characters escaped, or `none` when it is empty.
fn joined(repositories: &[String]) -> String {
    if repositories.is_empty() {
        "none".to_owned()
    } else {
        crate::question::listed(repositories)
    }
}

/// Returns `1 repository waits` or `<n> repositories wait`.
fn waits(count: usize) -> String {
    if count == 1 {
        "1 repository waits".to_owned()
    } else {
        format!("{count} repositories wait")
    }
}

impl fmt::Display for GrantFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NeedsPerson {
                repositories,
                asked,
                ..
            } => write!(
                formatter,
                "only a person at a terminal can grant {}, and {}: {}",
                asked.words(),
                waits(repositories.len()),
                joined(repositories)
            ),
            Self::Declined { repositories, .. } => write!(
                formatter,
                "the answer was not yes, so mxv granted nothing to the repositories {}",
                joined(repositories)
            ),
            Self::Busy {
                granted,
                left,
                first,
                path,
                ..
            } => {
                let (done, not) = parts(granted, left, first);
                write!(
                    formatter,
                    "another grant held the lock {} for the whole wait, so mxv granted {done} and not {not}",
                    seen(path)
                )
            }
        }
    }
}

impl std::error::Error for GrantFailure {}

impl Failure for GrantFailure {
    fn code(&self) -> Code<'_> {
        match self {
            Self::NeedsPerson { asked, .. } | Self::Declined { asked, .. } => match asked {
                Asked::Secrets => SECRET_NOT_GRANTED,
                Asked::Permissions | Asked::Both => PERMISSIONS_NOT_GRANTED,
            },
            Self::Busy { .. } => GRANTS_BUSY,
        }
    }

    // Only a person at a terminal can grant, because no flag or variable
    // answers the question.
    fn recovery(&self) -> Recovery {
        match self {
            Self::NeedsPerson { call, .. }
            | Self::Declined { call, .. }
            | Self::Busy { call, .. } => Recovery::after(
                format!(
                    "let a person at a terminal read and answer it, because {}",
                    grant_allows(*call == GrantCall::All)
                ),
                Then::Terminal(call.call()),
            ),
        }
    }

    fn alternatives(&self) -> Vec<Recovery> {
        match self {
            // The message can leave out some of the secrets that are left.
            Self::Busy { .. } => vec![list_left()],
            Self::NeedsPerson { .. } | Self::Declined { .. } => Vec::new(),
        }
    }

    fn fields(&self) -> Vec<Field<'_>> {
        match self {
            Self::NeedsPerson { repositories, .. } | Self::Declined { repositories, .. } => {
                vec![Field::new(
                    "repositories",
                    FieldValue::list(repositories.iter()),
                )]
            }
            Self::Busy {
                granted,
                left,
                path,
                ..
            } => vec![
                Field::new("granted", FieldValue::list(granted.iter())),
                Field::new("left", FieldValue::list(left.iter())),
                Field::new("path", shown(path)),
            ],
        }
    }
}

/// A failure of `mxv revoke`.
#[derive(Debug)]
pub(crate) enum RevokeFailure {
    /// Another grant held a grant file's lock of one repository for the
    /// whole lock wait, so mxv revoked the grants of the repositories
    /// before it and none from it on.
    Busy {
        /// The repositories whose grants mxv removed.
        revoked: Vec<String>,
        /// The repositories whose grants mxv did not remove, the busy one
        /// first.
        left: Vec<String>,
        /// The lock file that another grant held.
        path: PathBuf,
        /// The named workspaces of the repositories left, which the
        /// recovery revokes.
        workspaces: Vec<String>,
    },
}

impl fmt::Display for RevokeFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Busy {
                revoked,
                left,
                path,
                ..
            } => write!(
                formatter,
                "another grant held the lock {} for the whole wait, so mxv revoked {} and not {}",
                seen(path),
                joined(revoked),
                joined(left)
            ),
        }
    }
}

impl std::error::Error for RevokeFailure {}

impl Failure for RevokeFailure {
    fn code(&self) -> Code<'_> {
        match self {
            Self::Busy { .. } => GRANTS_BUSY,
        }
    }

    // A revoke grants nothing, so an agent may run it again.
    fn recovery(&self) -> Recovery {
        match self {
            Self::Busy { workspaces, .. } => Recovery::Run(
                workspaces
                    .iter()
                    .fold(Call::new(&["revoke"]), |call, name| {
                        call.value("workspaces", name)
                    })
                    .flag("yes"),
            ),
        }
    }

    fn fields(&self) -> Vec<Field<'_>> {
        match self {
            Self::Busy {
                revoked,
                left,
                path,
                ..
            } => vec![
                Field::new("revoked", FieldValue::list(revoked.iter())),
                Field::new("left", FieldValue::list(left.iter())),
                Field::new("path", shown(path)),
            ],
        }
    }
}
