//! The failures that only `mxv definition` has.

use std::fmt;

use crumbkit::{Call, Code, Failure, Recovery};
use multiverse::{RepoUrlError, quoted};

use crate::needs::origin_not_hosted;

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
        hint = "give the checkout an origin remote with a hosted URL, such as `git -C {dir} remote add origin https://github.com/<owner>/<repository>`, and run the command again",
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
        /// order.
        declared: Vec<String>,
        /// The `--repo` as given, or `None` when it was not.
        repo: Option<String>,
    },
    /// mxv refuses tables of mxv.toml, which a definition would leave out.
    #[failure(
        code = DEFINITION_INCOMPLETE,
        hint = "fix each table that a cause names, then run the same command again",
        causes = causes.clone()
    )]
    Incomplete {
        /// One line for each refused table, which names its file, line and
        /// code.
        causes: Vec<String>,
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

impl fmt::Display for DefinitionFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotACheckout { dir } => write!(
                formatter,
                "{dir} is missing or is outside any git checkout, so mxv prints no definition of it"
            ),
            Self::NoOrigin { dir } | Self::OriginNotHosted { dir, .. } => write!(
                formatter,
                "the checkout {dir} has no origin remote whose URL names a hosted repository, such as https://github.com/acme/app, so mxv cannot name its service"
            ),
            Self::UnknownUnit { unit, declared, .. } => write!(
                formatter,
                "mxv.toml declares no process or container named {}; it declares {}",
                quoted(unit),
                listed(declared)
            ),
            Self::Incomplete { causes } => match causes.len() {
                1 => formatter.write_str(
                    "mxv refuses 1 table of mxv.toml, so a definition would leave it out",
                ),
                count => write!(
                    formatter,
                    "mxv refuses {count} tables of mxv.toml, so a definition would leave them out"
                ),
            },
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
