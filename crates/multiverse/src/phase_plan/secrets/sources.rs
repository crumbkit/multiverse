//! Where the value of a secret variable comes from, and the sources that
//! the host gives mxv: the GitHub CLI's login, an AWS CLI profile and a
//! variable of mxv's own environment.
//!
//! A `[secrets.<NAME>]` table that names a source supplies the variable
//! `<NAME>` that a unit's starmap file declares `source = "secret"`, in
//! place of the file's own bind, as the `tables` module matches them.
//!
//! mxv reads a source only for a unit that a person granted the variable,
//! the store and the reference to, as it reads a 1Password reference, and
//! never prints or writes the value. The `reader` module runs `gh` and
//! `aws`.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::time::Instant;

use phase::SecretRead;
use starmap::Secret;

use super::{KEYCHAIN, SECRET_WAIT, SecretFailure, SecretProblem, declared::Declared};
use crate::manifest::{AwsField, HostSource};
use crate::printable::in_quotes;

mod reader;
mod tables;
#[cfg(test)]
mod tests;

pub(crate) use reader::HostReader;
pub(super) use tables::{SourceTables, ignored, tables, without};

/// Where the value of a secret variable comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SecretSource {
    /// The bind names `reference` in `store`, such as
    /// `op://acme-staging/auth/credential` in `1password`. mxv reads it
    /// only for a unit that a person granted it to.
    Reference {
        /// The store that holds the value, such as `1password`.
        store: String,
        /// The reference the store reads.
        reference: String,
    },
    /// A random value that the Keychain keeps, created on first use.
    Generated,
    /// A secret without a bind, which the login Keychain keeps once a
    /// person saved it under the service and account that
    /// [`super::SecretFailure::keychain`] names.
    Saved,
    /// A `[secrets.<NAME>]` table's source, which mxv reads only for a
    /// unit that a person granted its store and reference to.
    Host(HostSource),
}

impl SecretSource {
    /// Returns the store that holds the value.
    #[must_use]
    pub fn store(&self) -> &str {
        match self {
            Self::Reference { store, .. } => store,
            Self::Generated | Self::Saved => KEYCHAIN,
            Self::Host(source) => source.store(),
        }
    }

    /// Returns the reference the store reads, or `None` for a value that
    /// the Keychain keeps under the workspace. A source's reference is the
    /// one its grant names, such as `deploy#SecretAccessKey`.
    #[must_use]
    pub fn reference(&self) -> Option<Cow<'_, str>> {
        match self {
            Self::Reference { reference, .. } => Some(Cow::Borrowed(reference)),
            Self::Generated | Self::Saved => None,
            Self::Host(source) => Some(source.reference()),
        }
    }

    /// Returns where the value is read from, in words that hold no value:
    /// the reference, `the keychain`, or a source's words, such as `your
    /// GitHub login for github.com`.
    #[must_use]
    pub fn described(&self) -> String {
        match self {
            Self::Host(source) => source.described(),
            Self::Reference { .. } | Self::Generated | Self::Saved => self
                .reference()
                .map_or_else(|| format!("the {}", self.store()), Cow::into_owned),
        }
    }

    /// Returns what a person grants mxv to read, as the grant prompt names
    /// it: a reference in quotation marks and its store, such as
    /// `"op://vault/item/field" in 1password`, or a source and the command that reads it, such as
    /// ``your GitHub login for github.com, through `gh auth token` ``. An
    /// AWS profile's words name the field, which its grant names too.
    #[must_use]
    pub fn granted_words(&self) -> String {
        match self {
            Self::Host(source) => {
                let described = match source {
                    HostSource::AwsProfile { field, .. } => {
                        format!("the {} of {}", field.described(), source.described())
                    }
                    HostSource::GithubLogin { .. } | HostSource::Env { .. } => source.described(),
                };
                match source.read_command() {
                    Some(command) => format!("{described}, through `{command}`"),
                    None => described,
                }
            }
            Self::Reference { .. } | Self::Generated | Self::Saved => {
                let described = self
                    .reference()
                    .map_or_else(|| self.described(), |reference| in_quotes(&reference));
                format!("{described} in {}", self.store())
            }
        }
    }
}

/// Why a source that a person granted gave no value. None of its words
/// hold what a program printed, because `gh` and `aws` can print a token.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SourceFailure {
    /// mxv found the source's program on no directory of the caller's
    /// `PATH`, or could not start it.
    NotInstalled,
    /// The program exited with an error, such as when no one is signed in
    /// or a session expired.
    Failed,
    /// The program had not answered when the unit's [`SECRET_WAIT`] ran
    /// out, so mxv killed it and every process it started, or the unit's
    /// time had run out before the program started, so it did not run.
    TimedOut,
    /// An earlier unit of the run read the same host or profile, and the
    /// program had not answered when that unit's deadline ran out, so mxv
    /// did not run it again.
    TimedOutBefore,
    /// The program printed output that mxv could not read as a value.
    Unreadable,
    /// The AWS profile's credentials have no such field, as long-term
    /// credentials have no session token.
    NoField(AwsField),
    /// The variable is not set in mxv's environment.
    Unset,
}

impl SourceFailure {
    /// Returns why `source` gave no value, in a clause that holds no value
    /// and no output of a program.
    #[must_use]
    pub fn reason(self, source: &HostSource) -> String {
        let command = source.read_command().unwrap_or("the source");
        match self {
            Self::NotInstalled => format!(
                "mxv found no `{}` on PATH",
                source.program().map_or("program", |(program, _)| program)
            ),
            Self::Failed => format!("`{command}` exited with an error"),
            Self::TimedOut => format!(
                "`{command}` did not answer before the unit's {} seconds to read its secrets ran out",
                SECRET_WAIT.as_secs()
            ),
            Self::TimedOutBefore => format!(
                "`{command}` did not answer for an earlier unit of this run, so mxv did not run it again"
            ),
            Self::Unreadable => format!("`{command}` printed output that mxv could not read"),
            Self::NoField(field) => format!("the profile gives no {}", field.described()),
            Self::Unset => "it is not set".to_owned(),
        }
    }

    /// Returns what a person does so that `source` gives the variable
    /// `variable` its value, which names only mxv's own commands.
    #[must_use]
    pub fn remedy(self, source: &HostSource, variable: &str) -> String {
        let sign_in = source.sign_in().unwrap_or_default();
        match (self, source) {
            (_, HostSource::Env { variable: name }) => {
                format!("set {name} in the shell you run mxv from")
            }
            (Self::NotInstalled, _) => {
                let (program, tool) = source.program().unwrap_or(("", ""));
                format!("install {tool}, `{program}`, and sign in with `{sign_in}`")
            }
            (Self::NoField(AwsField::SessionToken), HostSource::AwsProfile { profile, .. }) => {
                format!(
                    "give the profile {profile} temporary credentials, or make {variable} optional in starmap.toml"
                )
            }
            _ => format!("sign in with `{sign_in}`"),
        }
    }
}

/// The reason mxv gives when no 1Password CLI is on PATH.
pub(super) const NO_ONE_PASSWORD: &str = "mxv found no 1Password CLI, `op`, on PATH";

impl SecretFailure {
    /// Reports whether the value is missing because the 1Password CLI is not
    /// on PATH, so no sign-in helps before a person installs it.
    #[doc(hidden)]
    #[must_use]
    pub fn lacks_program(&self) -> bool {
        matches!(&self.problem, SecretProblem::Unavailable { reason } if reason == NO_ONE_PASSWORD)
    }
}

impl SecretProblem {
    /// Returns why a variable from `source` has no value, in a clause without one.
    pub(super) fn why(&self, source: &SecretSource) -> String {
        match (self, source) {
            (Self::NotGranted, _) => "no person granted it".to_owned(),
            (Self::Unavailable { reason }, _) => reason.clone(),
            (Self::SetInManifest, _) => "the manifest's env writes a value for it".to_owned(),
            (Self::Source(failure), SecretSource::Host(host)) => failure.reason(host),
            (Self::Changed, _) => "its starmap file or approval changed".to_owned(),
            (Self::Source(_), _) => "the source gave no value".to_owned(),
        }
    }
}

/// Returns the value of each variable of `declared` whose source is a
/// `[secrets.*]` table's, read through `reader` by `deadline`, or why it
/// has none. A variable that `granted` does not name with its store and
/// reference is never read and fails as not granted.
pub(super) fn read(
    reader: &HostReader<'_>,
    declared: &[Declared],
    granted: &[SecretRead],
    deadline: Instant,
) -> BTreeMap<String, Result<Secret, SecretProblem>> {
    declared
        .iter()
        .filter_map(|declared| {
            let SecretSource::Host(source) = &declared.source else {
                return None;
            };
            let variable = declared.name.as_str();
            let read = SecretRead::new(variable, source.store(), &source.reference());
            let value = if granted.contains(&read) {
                reader.read(source, deadline).map_err(SecretProblem::Source)
            } else {
                Err(SecretProblem::NotGranted)
            };
            Some((variable.to_owned(), value))
        })
        .collect()
}
