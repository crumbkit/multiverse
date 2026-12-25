//! Reads a value from the GitHub CLI, the AWS CLI or the environment.
//!
//! [`HostReader`] runs `gh` and `aws` from an absolute directory of the
//! caller's `PATH`, with the caller's environment less the variables that
//! [`HostSource::withheld_variables`] names, so `gh` reads only its stored
//! login, with standard input closed, standard error discarded and
//! standard output held in memory, in a process group that it kills at the
//! unit's deadline. One reader runs each once for one host or profile, and
//! keeps the answer in memory, zeroed on drop. A command makes one before
//! its builds and one after them; a read that never started is not kept.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::time::Instant;

use crumbkit_process::Zeroizing;
use serde::Deserialize;
use starmap::Secret;

use super::SourceFailure;
use crate::clock;
use crate::host_binary::find_program;
use crate::manifest::{AwsField, HostSource};
use crate::phase_plan::CallerEnvironment;
use crate::process::{Printed, read_printed};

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
