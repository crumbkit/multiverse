//! Where the value of a secret variable comes from, and the sources that
//! the host gives mxv: the GitHub CLI's login, an AWS CLI profile and a
//! variable of mxv's own environment.
//!
//! A `[secrets.<NAME>]` table that names a source supplies the variable
//! `<NAME>` that a unit's starmap file declares `source = "secret"`, in
//! place of the file's own bind. A checkout's table reaches only the units
//! of that checkout, and the workspace manifest's reaches every unit; when
//! both name a variable, the checkout's own table wins for its units.
//!
//! mxv reads a source only for a unit that a person granted the variable,
//! the store and the reference to, as it reads a 1Password reference, and
//! never prints or writes the value. [`HostReader`] runs `gh` and `aws`
//! from an absolute directory of the caller's `PATH`, with the caller's
//! environment less the variables that
//! [`HostSource::withheld_variables`] names, so `gh` reads only its stored
//! login, with standard input closed, standard error discarded and
//! standard output held in memory, in a process group that it kills at the
//! unit's deadline. One reader runs each once for one host or profile, and
//! keeps the answer in memory, zeroed on drop. A command makes one before
//! its builds and one after them; a read that never started is not kept.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Instant;

use crumbkit_process::Zeroizing;
use phase::SecretRead;
use serde::Deserialize;
use starmap::{Secret, Source, Spec};

use super::{KEYCHAIN, SECRET_WAIT, SecretFailure, SecretProblem, declared::Declared};
use crate::clock;
use crate::host_binary::find_program;
use crate::manifest::{AwsField, HostSource, MANIFEST_FILE, Process};
use crate::needs::Holder;
use crate::phase_plan::{CallerEnvironment, Inputs, Unrunnable, UnrunnableKind, lexical, placed};
use crate::printable::in_quotes;
use crate::process::{Printed, read_printed};
use crate::runs::ProcessNote;

#[cfg(test)]
mod tests;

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

/// Returns the `[secrets.*]` tables with a source that reach the process
/// `name` of `inputs`, by variable, each with the file that declares it:
/// the workspace manifest's, then its own checkout's, which wins.
///
/// # Errors
///
/// Returns the errors of [`placed`].
pub(super) fn tables(
    inputs: &Inputs<'_>,
    name: &str,
    process: &Process,
) -> Result<BTreeMap<String, (HostSource, PathBuf)>, Unrunnable> {
    let sources = &inputs.manifest.secret_sources;
    let mut found = BTreeMap::new();
    if sources.is_empty() {
        return Ok(found);
    }
    let file_name = inputs.workspace_dir.map_or(MANIFEST_FILE, |(_, file)| file);
    let workspace_file = inputs.workspace_dir.map_or_else(
        || inputs.checkout.join(file_name),
        |(dir, file)| dir.join(file),
    );
    let mut held = vec![(Holder::Workspace, workspace_file)];
    // The checkouts are every root but the last, which is the workspace's
    // own directory, as `phase_plan::roots` lists them.
    let (source, _) = placed(inputs, name, process)?;
    let checkouts = inputs.roots.split_last().map_or(&[][..], |(_, rest)| rest);
    if let Some(root) = checkouts
        .iter()
        .find(|root| lexical(root) == lexical(&source))
        && let Some(folder) = root.file_name()
    {
        let holder = Holder::Checkout(folder.to_string_lossy().into_owned());
        held.push((holder, root.join(file_name)));
    }
    for (holder, file) in held {
        for (variable, table) in sources.get(&holder).into_iter().flatten() {
            found.insert(variable.clone(), (table.clone(), file.clone()));
        }
    }
    Ok(found)
}

/// Returns `spec` without each variable of `declared` whose value a
/// `[secrets.*]` table's source gives, so starmap reads no store for it.
///
/// starmap 0.4 cannot remove a variable from a parsed [`Spec`], so this
/// edits the spec's TOML and parses it again, as the deployed tables'
/// references do.
///
/// # Errors
///
/// Returns [`Unrunnable`] of [`UnrunnableKind::Plan`] when the spec
/// without them does not parse. The failure names starmap's problem codes
/// and quotes no bind.
pub(super) fn without(name: &str, spec: Spec, declared: &[Declared]) -> Result<Spec, Unrunnable> {
    let variables: Vec<&str> = declared
        .iter()
        .filter(|declared| matches!(declared.source, SecretSource::Host(_)))
        .map(|declared| declared.name.as_str())
        .collect();
    if variables.is_empty() {
        return Ok(spec);
    }
    let failed = |reason: String| Unrunnable {
        kind: UnrunnableKind::Plan,
        unit: Some(name.to_owned()),
        message: format!(
            "the secret sources of mxv.toml cannot replace the binds of the starmap file of `{name}`: {reason}"
        ),
    };
    let mut table: toml::Table = spec
        .to_toml()
        .parse()
        .map_err(|error: toml::de::Error| failed(in_quotes(error.message())))?;
    if let Some(declared) = table
        .get_mut("variables")
        .and_then(toml::Value::as_table_mut)
    {
        declared.retain(|variable, _| !variables.contains(&variable));
    }
    let text = toml::to_string(&table).map_err(|error| failed(error.to_string()))?;
    // starmap's own message may quote a bind's value, so only its codes
    // reach the failure.
    Spec::parse(&text).map_err(|error| {
        failed(format!(
            "starmap rejected the result ({}); check the manifest's secret sources and the starmap binds",
            super::reparsed::refused_codes(&error)
        ))
    })
}

/// Returns a warning for each of `tables` whose variable the starmap file
/// `spec` of the unit `name` declares but does not read through it: one
/// the host generates, which keeps its own source, or one that is no
/// secret, such as a setting. A table whose variable the file does not
/// declare is for other units and gives this one no warning.
pub(super) fn ignored(
    name: &str,
    spec: &Spec,
    tables: &BTreeMap<String, (HostSource, PathBuf)>,
) -> Vec<ProcessNote> {
    spec.variables()
        .filter(|(variable, _)| tables.contains_key(variable.as_str()))
        .filter_map(|(variable, declared)| {
            let why = match declared.source() {
                Source::Secret { .. } => return None,
                Source::Generated { .. } => format!("generates {}", variable.as_str()),
                // starmap marks the source non-exhaustive; a source that a
                // later starmap adds is no secret of mxv's either.
                Source::Setting { .. } | Source::Inherited | Source::Provided(_) | _ => {
                    format!("does not declare {} a secret", variable.as_str())
                }
            };
            Some(ProcessNote::SecretDefaulted {
                variable: variable.as_str().to_owned(),
                message: format!(
                    "mxv ignored the source of `[secrets.{}]` because the starmap file of {name} {why}",
                    variable.as_str()
                ),
            })
        })
        .collect()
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

/// The credentials that `aws configure export-credentials` prints, by the
/// keys of its JSON. A key that it leaves out, or holds empty, is `None`.
#[derive(Deserialize)]
struct AwsCredentials {
    /// The access key id.
    #[serde(rename = "AccessKeyId")]
    access_key_id: Option<String>,
    /// The secret access key.
    #[serde(rename = "SecretAccessKey")]
    secret_access_key: Option<String>,
    /// The session token of temporary credentials.
    #[serde(rename = "SessionToken")]
    session_token: Option<String>,
}

/// The fields of one profile's credentials, each zeroed on drop.
type Fields = BTreeMap<AwsField, Secret>;

/// The reader of the host's sources for one round of reads, which runs `gh` and
/// `aws` from the caller's `PATH` and reads variables of the caller's
/// environment. It keeps what each host and profile gave, a timeout of a
/// program that ran included, so it runs each program at most once for
/// it.
pub(crate) struct HostReader<'a> {
    /// The environment that mxv's `main` read.
    caller: &'a CallerEnvironment,
    /// What `gh auth token` gave for each host.
    tokens: RefCell<BTreeMap<String, Result<Secret, SourceFailure>>>,
    /// What `aws configure export-credentials` gave for each profile.
    profiles: RefCell<BTreeMap<String, Result<Fields, SourceFailure>>>,
}

impl<'a> HostReader<'a> {
    /// Returns the reader of the sources of `caller`, which has read
    /// nothing yet.
    pub(crate) fn new(caller: &'a CallerEnvironment) -> Self {
        Self {
            caller,
            tokens: RefCell::new(BTreeMap::new()),
            profiles: RefCell::new(BTreeMap::new()),
        }
    }

    /// Returns the value of `source`, read by `deadline`, or why it has
    /// none. The caller has checked that a person granted it.
    pub(crate) fn read(
        &self,
        source: &HostSource,
        deadline: Instant,
    ) -> Result<Secret, SourceFailure> {
        match source {
            HostSource::GithubLogin { host } => {
                let mut tokens = self.tokens.borrow_mut();
                let token = kept(&mut tokens, host, deadline, || {
                    self.printed(source, deadline).and_then(token_of)
                });
                token.map(|token| token.duplicate())
            }
            HostSource::AwsProfile { profile, field } => {
                let mut profiles = self.profiles.borrow_mut();
                let fields = kept(&mut profiles, profile, deadline, || {
                    self.printed(source, deadline).and_then(fields_of)
                });
                match fields {
                    Ok(fields) => fields
                        .get(field)
                        .map(Secret::duplicate)
                        .ok_or(SourceFailure::NoField(*field)),
                    Err(error) => Err(error),
                }
            }
            HostSource::Env { variable } => self
                .caller
                .variable(variable)
                .filter(|value| !value.is_empty())
                .map(|value| Secret::new(value.to_owned()))
                .ok_or(SourceFailure::Unset),
        }
    }

    /// Runs the program that prints the value of `source` until `deadline`
    /// and returns what it printed.
    fn printed(
        &self,
        source: &HostSource,
        deadline: Instant,
    ) -> Result<Zeroizing<Vec<u8>>, SourceFailure> {
        let words = source.read_words().unwrap_or_default();
        let Some((program, arguments)) = words.split_first() else {
            return Err(SourceFailure::NotInstalled);
        };
        let Some(found) = find_program(&self.caller.path_dirs(), program) else {
            return Err(SourceFailure::NotInstalled);
        };
        let env = self.caller.for_source_program(source.withheld_variables());
        match read_printed(&found, arguments, &env, deadline) {
            Printed::Output(bytes) => Ok(bytes),
            Printed::Failed => Err(SourceFailure::Failed),
            Printed::Unstartable => Err(SourceFailure::NotInstalled),
            Printed::TimedOut => Err(SourceFailure::TimedOut),
        }
    }
}

/// Returns what `cache` keeps for `key`, or what `read` gives by
/// `deadline`, which it keeps. A read that ran until the deadline is kept
/// as [`SourceFailure::TimedOutBefore`], so the next unit of the run says
/// that an earlier read timed out and does not wait for the program again.
/// When the deadline has already passed, as when an earlier source of the
/// same unit used up the unit's time, the program does not run, the read
/// times out, and nothing is kept, so a later unit runs it.
fn kept<'c, T>(
    cache: &'c mut BTreeMap<String, Result<T, SourceFailure>>,
    key: &str,
    deadline: Instant,
    read: impl FnOnce() -> Result<T, SourceFailure>,
) -> Result<&'c T, SourceFailure> {
    if !cache.contains_key(key) {
        if clock::now() >= deadline {
            return Err(SourceFailure::TimedOut);
        }
        let result = read();
        if result.as_ref().err() == Some(&SourceFailure::TimedOut) {
            cache.insert(key.to_owned(), Err(SourceFailure::TimedOutBefore));
            return Err(SourceFailure::TimedOut);
        }
        cache.insert(key.to_owned(), result);
    }
    cache[key].as_ref().map_err(|error| *error)
}

/// Returns the token that `gh auth token` printed: one line of UTF-8 text
/// without spaces, with its line break dropped.
fn token_of(printed: Zeroizing<Vec<u8>>) -> Result<Secret, SourceFailure> {
    let text = std::str::from_utf8(&printed).map_err(|_| SourceFailure::Unreadable)?;
    let token = text.strip_suffix('\n').unwrap_or(text);
    let token = token.strip_suffix('\r').unwrap_or(token);
    if token.is_empty() || token.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(SourceFailure::Unreadable);
    }
    Ok(Secret::new(token.to_owned()))
}

/// Returns the fields of the credentials that `aws configure
/// export-credentials` printed as JSON. The parser's own error is never
/// kept, because it can quote the output.
fn fields_of(printed: Zeroizing<Vec<u8>>) -> Result<Fields, SourceFailure> {
    let credentials: AwsCredentials =
        serde_json::from_slice(&printed).map_err(|_| SourceFailure::Unreadable)?;
    Ok([
        (AwsField::AccessKeyId, credentials.access_key_id),
        (AwsField::SecretAccessKey, credentials.secret_access_key),
        (AwsField::SessionToken, credentials.session_token),
    ]
    .into_iter()
    .filter_map(|(field, value)| {
        let value = value.filter(|value| !value.is_empty())?;
        Some((field, Secret::new(value)))
    })
    .collect())
}
