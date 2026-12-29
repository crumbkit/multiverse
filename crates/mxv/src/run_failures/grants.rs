//! The failures of `mxv grant`, which grants many repositories at one yes, and
//! the failure of `mxv revoke`. [`lacking`](super::lacking) holds the refusal of
//! `mxv up` and `mxv restart`.

use std::fmt;
use std::path::PathBuf;

use crumbkit::{Call, Code, Failure, Field, FieldValue, Recovery, Then};
use multiverse::in_quotes;

use super::unfinished::{Partly, list_left, parts};
use super::{PERMISSIONS_NOT_GRANTED, SECRET_NOT_GRANTED};
use crate::caller::grant_allows;
use crate::failures::{GRANTS_BUSY, MxvFailure, shown};
use crate::grants::Asked;
use crate::question::seen;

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
                let (done, not) = parts(granted, left, *first);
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

/// What a revoke is of.
#[derive(Clone, Debug)]
pub(crate) struct Revokee {
    /// The name of the repository or of the workspace.
    pub(crate) name: String,
    /// Whether it is the workspace itself.
    pub(crate) workspace: bool,
}

/// Returns `revokees` in words, or `none` when there are none.
fn told(revokees: &[Revokee]) -> String {
    let told = revokees.iter().map(|revokee| {
        let kind = if revokee.workspace {
            "the workspace "
        } else {
            ""
        };
        format!("{kind}{}", in_quotes(&revokee.name))
    });
    let told: Vec<String> = told.collect();
    if told.is_empty() {
        "none".to_owned()
    } else {
        told.join(", ")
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
    /// mxv could not open or remove a grant file, or take its lock, so a grant
    /// file of the repositories left may be there. It removed every other file
    /// that it could, of each repository.
    Unfinished {
        /// The first failure, which names its file.
        error: Box<MxvFailure>,
        /// The failures of other files, each of which names its file.
        others: Vec<MxvFailure>,
        /// The repositories, or workspaces, without any grant left.
        revoked: Vec<Revokee>,
        /// The repositories, or workspaces, that may still hold a grant.
        left: Vec<Revokee>,
        /// The named workspaces of the repositories left, which the
        /// recovery revokes.
        workspaces: Vec<String>,
    },
}

/// Returns the call that revokes the grants of `workspaces`.
fn revoke_again(workspaces: &[String]) -> Call {
    let named = workspaces.iter();
    named
        .fold(Call::new(&["revoke"]), |call, name| {
            call.value("workspaces", name)
        })
        .flag("yes")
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
            Self::Unfinished {
                error,
                others,
                revoked,
                left,
                ..
            } => {
                write!(formatter, "{error}")?;
                for other in others {
                    write!(formatter, "; {other}")?;
                }
                write!(
                    formatter,
                    "; mxv removed every grant file of {} that it could, but one or more may be left, so their revoke is not finished; repositories whose revoke is finished: {}",
                    told(left),
                    told(revoked)
                )
            }
        }
    }
}

impl std::error::Error for RevokeFailure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Busy { .. } => None,
            Self::Unfinished { error, .. } => error.source(),
        }
    }
}

impl Failure for RevokeFailure {
    fn code(&self) -> Code<'_> {
        match self {
            Self::Busy { .. } => GRANTS_BUSY,
            Self::Unfinished { error, .. } => error.code(),
        }
    }

    fn causes(&self) -> Vec<String> {
        match self {
            Self::Busy { .. } => Vec::new(),
            Self::Unfinished { error, others, .. } => {
                let all = std::iter::once(&**error).chain(others);
                all.flat_map(Failure::causes).collect()
            }
        }
    }

    // A revoke grants nothing, so an agent may run it again.
    fn recovery(&self) -> Recovery {
        match self {
            Self::Busy { workspaces, .. } => Recovery::Run(revoke_again(workspaces)),
            Self::Unfinished { workspaces, .. } => Recovery::after(
                "let a person repair each file that the message names, or move it away",
                Then::Run(revoke_again(workspaces)),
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
            Self::Unfinished {
                error,
                revoked,
                left,
                ..
            } => {
                let mut fields = error.fields();
                let names = |of: &[Revokee]| -> Vec<String> {
                    of.iter().map(|revokee| revokee.name.clone()).collect()
                };
                fields.push(Field::new("revoked", FieldValue::list(names(revoked))));
                fields.push(Field::new("left", FieldValue::list(names(left))));
                fields
            }
        }
    }
}
