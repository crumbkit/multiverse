//! The failures that only `mxv definition` has.

use std::fmt;

use crumbkit::{Call, Code, Failure, Recovery};
use multiverse::{RepoUrlError, in_quotes, printable, quoted};

use crate::failures::steps::retry_after;
use crate::needs::{origin_missing, origin_not_hosted};

/// The code of a directory that is missing or outside any git checkout.
pub const DEFINITION_NOT_A_CHECKOUT: Code = Code::from_spelling("mxv::definition::not_a_checkout");
/// The code of a checkout whose `origin` remote is missing or names no
/// hosted repository.
pub const DEFINITION_NO_ORIGIN: Code = Code::from_spelling("mxv::definition::no_origin");
/// The code of a `--unit` that mxv.toml does not declare.
pub const DEFINITION_UNKNOWN_UNIT: Code = Code::from_spelling("mxv::definition::unknown_unit");
/// The code of an mxv.toml with a table that mxv refuses, which a
/// definition would leave out.
pub const DEFINITION_INCOMPLETE: Code = Code::from_spelling("mxv::definition::incomplete");
/// The code of a repository inside a checkout of a workspace that keeps no
/// git directory for it.
pub const DEFINITION_INSIDE_CHECKOUT: Code =
    Code::from_spelling("mxv::definition::inside_checkout");
/// The code of a repository inside another one, when mxv cannot tell whether a
/// workspace holds them.
pub const DEFINITION_OUTER_UNKNOWN: Code = Code::from_spelling("mxv::definition::outer_unknown");

/// A failure of `mxv definition`.
#[derive(Debug, Failure)]
pub(crate) enum DefinitionFailure {
    /// The directory is missing or outside any git checkout.
    #[failure(
        code = DEFINITION_NOT_A_CHECKOUT,
        hint = "pass --repo a directory inside a git checkout",
        field(dir = dir)
    )]
    NotACheckout {
        /// The directory, made absolute.
        dir: String,
    },
    /// The checkout has no `origin` remote.
    #[failure(
        code = DEFINITION_NO_ORIGIN,
        recovery = origin_missing(dir),
        field(dir = dir)
    )]
    NoOrigin {
        /// The checkout's top directory.
        dir: String,
    },
    /// The checkout's `origin` remote exists, but mxv refuses its URL, or
    /// it names no hosted repository, such as a path on this machine.
    #[failure(
        code = DEFINITION_NO_ORIGIN,
        recovery = origin_not_hosted(dir, *refusal),
        field(dir = dir)
    )]
    OriginNotHosted {
        /// The checkout's top directory.
        dir: String,
        /// Why mxv refuses the URL, or `None` for a URL that mxv reads but
        /// that names no hosted repository. It holds no part of the URL.
        refusal: Option<RepoUrlError>,
    },
    /// The repository lies inside a checkout of a workspace, and that checkout
    /// keeps no git directory for it.
    #[failure(
        code = DEFINITION_INSIDE_CHECKOUT,
        hint = "clone the repository outside the workspace, and run the command in that clone",
        field(dir = dir),
        field(checkout = checkout)
    )]
    InsideCheckout {
        /// The repository's top directory.
        dir: String,
        /// The checkout's top directory.
        checkout: String,
    },
    /// The repository lies inside another one, and mxv cannot read every record
    /// of a workspace.
    #[failure(
        code = DEFINITION_OUTER_UNKNOWN,
        recovery = retry_after("repair what the cause names"),
        field(dir = dir),
        causes = vec![printable(problem).to_string()]
    )]
    OuterUnknown {
        /// The repository's top directory.
        dir: String,
        /// Why mxv cannot read the records.
        problem: String,
    },
    /// A `--unit` names no process or container of mxv.toml.
    #[failure(
        code = DEFINITION_UNKNOWN_UNIT,
        recovery = definition_call(repo.as_deref()),
        field(unit = unit)
    )]
    UnknownUnit {
        /// The unit that `--unit` names.
        unit: String,
        /// The processes and containers that mxv.toml declares, in name
        /// order, or `None` when the checkout has no mxv.toml.
        declared: Option<Vec<String>>,
        /// The `--repo` as given, or `None` when it was not.
        repo: Option<String>,
    },
    /// mxv refuses tables of mxv.toml or starmap binds to needs that it
    /// does not declare, which a definition would leave out.
    #[failure(
        code = DEFINITION_INCOMPLETE,
        recovery = incomplete_recovery(*tables, *binds),
        causes = causes.iter().map(|cause| printable(cause)).collect::<Vec<_>>()
    )]
    Incomplete {
        /// One line for each refused table or bind, which names its file.
        causes: Vec<String>,
        /// How many tables of mxv.toml mxv refuses.
        tables: usize,
        /// How many starmap binds name a need that mxv.toml does not
        /// declare.
        binds: usize,
    },
}

/// Returns the recovery that runs `mxv definition`, with `--repo` when the
/// command was given one.
fn definition_call(repo: Option<&str>) -> Recovery {
    let call = Call::new(&["definition"]);
    Recovery::Run(match repo {
        Some(repo) => call.value("repo", repo),
        None => call,
    })
}

/// Returns the recovery of a definition that leaves out `tables` refused
/// tables and `binds` binds to undeclared needs.
fn incomplete_recovery(tables: usize, binds: usize) -> Recovery {
    let what = match (tables, binds) {
        (_, 0) => "table",
        (0, _) => "bind",
        _ => "table or bind",
    };
    retry_after(format!("fix each {what} that a cause names"))
}

/// Returns `count` and `noun`, plural unless `count` is 1, such as
/// `1 table` or `2 binds`.
fn counted(count: usize, noun: &str) -> String {
    if count == 1 {
        format!("1 {noun}")
    } else {
        format!("{count} {noun}s")
    }
}

impl fmt::Display for DefinitionFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotACheckout { dir } => write!(
                formatter,
                "{} is missing or is outside any git checkout, so mxv prints no definition of it",
                in_quotes(dir)
            ),
            Self::InsideCheckout { dir, checkout } => write!(
                formatter,
                "the repository {} lies inside the checkout {} of a workspace, and that checkout keeps no git directory for it, so mxv prints no definition of it",
                in_quotes(dir),
                in_quotes(checkout)
            ),
            Self::OuterUnknown { dir, .. } => write!(
                formatter,
                "the repository {} lies inside another one, and mxv cannot tell whether that one is a checkout of a workspace, so it prints no definition",
                in_quotes(dir)
            ),
            Self::OriginNotHosted {
                dir,
                refusal: Some(refusal),
            } => write!(
                formatter,
                "the origin of the checkout {} is a URL {refusal}, so mxv cannot name its service",
                in_quotes(dir)
            ),
            Self::NoOrigin { dir } | Self::OriginNotHosted { dir, refusal: None } => write!(
                formatter,
                "the checkout {} has no origin remote whose URL names a hosted repository, such as https://github.com/acme/app, so mxv cannot name its service",
                in_quotes(dir)
            ),
            Self::UnknownUnit {
                unit,
                declared: None,
                ..
            } => write!(
                formatter,
                "the checkout has no mxv.toml, so it declares no process or container named {}",
                quoted(unit)
            ),
            Self::UnknownUnit {
                unit,
                declared: Some(declared),
                ..
            } => write!(
                formatter,
                "mxv.toml declares no process or container named {}; it declares {}",
                quoted(unit),
                listed(declared)
            ),
            Self::Incomplete { tables, binds, .. } => {
                let refused = match (*tables, *binds) {
                    (tables, 0) => format!("{} of mxv.toml", counted(tables, "table")),
                    (0, binds) => format!("{} of a starmap file", counted(binds, "bind")),
                    (tables, binds) => format!(
                        "{} of mxv.toml and {} of a starmap file",
                        counted(tables, "table"),
                        counted(binds, "bind")
                    ),
                };
                let them = if tables + binds == 1 { "it" } else { "them" };
                write!(
                    formatter,
                    "mxv refuses {refused}, so a definition would leave {them} out"
                )
            }
        }
    }
}

impl std::error::Error for DefinitionFailure {}

/// Returns `names` in backticks, joined by commas and `and`, or `none`.
fn listed(names: &[String]) -> String {
    let quoted: Vec<String> = names.iter().map(|name| quoted(name).to_string()).collect();
    match quoted.as_slice() {
        [] => "none".to_owned(),
        [only] => only.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}
