//! Why a manifest is refused: the public error, its sentences, and the
//! builder that gives each error the line of its value.

use std::fmt;
use std::ops::Range;
use std::path::{Path, PathBuf};

use super::not_parsed::{self, Stage};
use super::{MANIFEST_VERSION, StarmapFound, other_units};
use crate::host::ManifestNames;
use crate::name::{is_quotable, quoted, quoted_path};

/// A manifest that cannot be read or understood.
#[derive(Debug)]
#[non_exhaustive]
pub struct ManifestError {
    /// The manifest's path.
    pub path: PathBuf,
    /// The line, counted from 1, that the problem is on, when the problem
    /// has one.
    pub line: Option<usize>,
    /// What is wrong.
    pub problem: ManifestProblem,
}

/// What is wrong with a manifest.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ManifestProblem {
    /// The manifest holds a key that the schema does not declare.
    UnknownKey {
        /// The key, when [`crate::is_quotable`] holds for it. Any other
        /// key is `None`, because a key of the file can be a secret, such
        /// as a 1Password reference or a token written where a name
        /// belongs, and a consumer quotes what it holds.
        key: Option<String>,
    },
    /// The manifest states a version that a later version of mxv reads.
    Newer {
        /// The version that the manifest states.
        version: u64,
    },
    /// The manifest holds a section that a later version of mxv reads.
    Reserved {
        /// The section, such as `containers`.
        section: String,
    },
    /// The manifest is not valid TOML of the schema, or a value breaks a
    /// rule, such as a reference to a port it does not declare.
    Invalid {
        /// What is wrong, in a sentence.
        message: String,
    },
    /// The manifest exists, and cannot be read.
    Unreadable {
        /// Why it cannot be read.
        message: String,
    },
    /// A process or container has a name that phase cannot run an app
    /// under: phase names a container's compose project after the unit,
    /// and a project name holds only lowercase letters, digits, `-` and
    /// `_`.
    UnitName {
        /// The unit's name.
        name: String,
    },
    /// The manifest parses, and phase cannot run it, such as a process
    /// that sets `PATH`, which phase gives every process itself.
    Unrunnable {
        /// What is wrong, in a sentence.
        message: String,
    },
    /// The manifest declares a process, container or port whose name, once
    /// a workspace with several checkouts merges its manifests, equals a
    /// name that another of the workspace's manifests declares.
    NameClash {
        /// The merged name, such as `api-server`.
        name: String,
        /// The other manifest that declares the name.
        other: PathBuf,
    },
    /// Two services declare one table or queue differently, or bind one
    /// variable of a process that needs both to different values. Every
    /// service of a workspace shares the backend of its kind, so a
    /// resource name means one resource.
    ServiceClash {
        /// The resource's or the variable's name.
        name: String,
        /// What clashes, in a sentence.
        message: String,
    },
    /// A postgres service of a checkout's own file has a merged name that
    /// leaves its group role no room within PostgreSQL's limit of 63 bytes.
    PostgresNameTooLong {
        /// The checkout's folder.
        checkout: String,
        /// The service's merged name, `<prefix>-<service>`.
        service: String,
    },
    /// MySQL cannot hold a mysql service's database, or two accounts clash.
    MysqlDatabase {
        /// The checkout's folder, for a service of a checkout's own file.
        checkout: Option<String>,
        /// The service's name, as its file writes it.
        service: String,
        /// What is wrong with the database or the accounts, boxed so that
        /// every manifest error stays small.
        problem: Box<crate::service::native::mysql::DatabaseProblem>,
    },
    /// The file that a process's `starmap` key names is missing, is a
    /// symbolic link, is not a regular file, reaches outside its checkout
    /// through a linked directory, or cannot be checked.
    StarmapFile {
        /// The process's name, as its manifest writes it.
        unit: String,
        /// The file, relative to the checkout, as the manifest names it
        /// once normalised.
        file: PathBuf,
        /// What mxv found at the file's path.
        found: StarmapFound,
    },
    /// A unit names `<checkout>/<name>`, and the workspace has no checkout
    /// of that folder and does not mark it deployed.
    NoCheckout {
        /// The unit, as its manifest writes it.
        unit: String,
        /// The checkout's folder.
        checkout: String,
        /// The unit of that checkout.
        name: String,
    },
}

/// Returns the place that a message names for `path` and its line.
pub(super) fn place(path: &Path, line: Option<usize>) -> String {
    let path = crate::printable::path_in_quotes(path);
    line.map_or_else(|| path.to_string(), |line| format!("{path}:{line}"))
}

impl fmt::Display for ManifestError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let place = place(&self.path, self.line);
        match &self.problem {
            ManifestProblem::UnknownKey { key } => match key {
                Some(key) => write!(
                    formatter,
                    "{place}: the manifest has the unknown key {key_q}",
                    key_q = quoted(key)
                ),
                None => write!(formatter, "{place}: the manifest has an unknown key"),
            },
            ManifestProblem::Newer { version } => write!(
                formatter,
                "{place}: the manifest is version {version}, and this mxv reads version {MANIFEST_VERSION}"
            ),
            ManifestProblem::Reserved { section } => write!(
                formatter,
                "{place}: the section {section_q} is reserved for a later version of mxv",
                section_q = quoted(section)
            ),
            ManifestProblem::Invalid { message }
            | ManifestProblem::Unrunnable { message }
            | ManifestProblem::ServiceClash { message, .. } => {
                write!(formatter, "{place}: {message}")
            }
            ManifestProblem::UnitName { name } => write!(
                formatter,
                "{place}: {name_q} is not a name mxv can run, which holds 1 to 64 lowercase letters, digits, '-' and '_' and starts with a letter or a digit",
                name_q = quoted(name)
            ),
            ManifestProblem::Unreadable { message } => {
                write!(formatter, "cannot read {place}: {message}")
            }
            ManifestProblem::NameClash { name, other } => write!(
                formatter,
                "{place}: the workspace's merged manifest has two units or two ports named {name_q}, one from this file and one from {}",
                crate::printable::path_in_quotes(other),
                name_q = quoted(name)
            ),
            ManifestProblem::PostgresNameTooLong { checkout, service } => {
                crate::service::native::postgres::write_name_too_long(
                    formatter, &self.path, checkout, service,
                )
            }
            ManifestProblem::MysqlDatabase {
                checkout,
                service,
                problem,
            } => crate::service::native::mysql::write_problem(
                formatter,
                &self.path,
                checkout.as_deref(),
                service,
                problem,
            ),
            ManifestProblem::NoCheckout {
                unit,
                checkout,
                name,
            } => other_units::fmt_no_checkout(formatter, &place, unit, checkout, name),
            ManifestProblem::StarmapFile { unit, file, found } => {
                let what = match found {
                    StarmapFound::Missing => "does not exist",
                    StarmapFound::Link => {
                        "is a symbolic link or reaches outside the checkout through a linked directory, and a starmap file is a regular file inside the checkout"
                    }
                    StarmapFound::NotAFile => "is not a regular file",
                    StarmapFound::Unreadable => {
                        "cannot be checked, because its file type cannot be read"
                    }
                };
                write!(
                    formatter,
                    "{place}: the starmap file {} of {unit_q} {what}",
                    quoted_path(file),
                    unit_q = quoted(unit)
                )
            }
        }
    }
}

impl std::error::Error for ManifestError {}

/// Builds the errors of one manifest's text, with the line of each span.
pub(super) struct Errors<'a> {
    /// The manifest's path.
    pub(super) path: &'a Path,
    /// The manifest's text.
    pub(super) text: &'a str,
    /// The names of the host that reads the manifest.
    pub(super) names: &'a ManifestNames,
}

impl Errors<'_> {
    /// Returns the line, counted from 1, at the start of `span`.
    pub(super) fn line(&self, span: &Range<usize>) -> usize {
        let end = span.start.min(self.text.len());
        self.text
            .get(..end)
            .map_or(0, |before| before.matches('\n').count())
            + 1
    }

    /// Returns the error of `problem` on the line of `span`.
    pub(super) fn at(
        &self,
        span: Option<&Range<usize>>,
        problem: ManifestProblem,
    ) -> ManifestError {
        ManifestError {
            path: self.path.to_path_buf(),
            line: span.map(|span| self.line(span)),
            problem,
        }
    }

    /// Returns an invalid-manifest error with `message` on the line of
    /// `span`.
    pub(super) fn invalid(&self, span: &Range<usize>, message: String) -> ManifestError {
        self.at(Some(span), ManifestProblem::Invalid { message })
    }

    /// Returns the error of a TOML or schema error that `stage` of the
    /// parse found. Its message names the key path and a fixed code, and
    /// never holds toml's or serde's own message, which can quote the
    /// value, such as a secret reference.
    pub(super) fn of_toml(&self, stage: Stage, error: &toml::de::Error) -> ManifestError {
        let message = error.message();
        let span = error.span();
        let problem = match (stage, unknown_field(message)) {
            (Stage::Schema, Some(key)) => ManifestProblem::UnknownKey {
                key: is_quotable(&key).then_some(key),
            },
            _ => ManifestProblem::Invalid {
                message: not_parsed::sentence(self.text, stage, message, span.as_ref()),
            },
        };
        self.at(span.as_ref(), problem)
    }
}

/// Returns the key of serde's message about an unknown field, such as
/// ``unknown field `command`, expected one of ...``.
fn unknown_field(message: &str) -> Option<String> {
    let rest = message.strip_prefix("unknown field `")?;
    let end = rest.find('`')?;
    rest.get(..end).map(str::to_owned)
}
