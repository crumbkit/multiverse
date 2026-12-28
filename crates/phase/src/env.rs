//! The seam through which an app's environment reaches its process.
//!
//! phase defines these traits, and starmap implements them. A value takes
//! only these paths: from the [`EnvironmentSource`]'s resolvers into an
//! [`AppliedEnvironment`], and from there into the `Command` of a keeper or
//! a `docker compose up` child, or, for a container's secret file, through
//! [`AppliedEnvironment::write_value`] into the standard input of `docker
//! exec`. Neither trait has a method that returns a value, and neither
//! requires `Debug`, `Display` or `Serialize`, so phase cannot put a value
//! in a plan, a record, a status document, a log or an error.
//!
//! Once a value is applied to a `Command`, the `Command` holds it, and
//! `Command`'s own `Debug` output and `get_envs` show it. The engine's
//! host and container modules, which own every `Command`, never format one
//! or read its environment back.

use std::collections::BTreeSet;
use std::error::Error;
use std::fmt;
use std::io;
use std::process::Command;
use std::time::{Instant, SystemTime};

use crate::name::{AppName, ProcessName, is_loader_variable};

pub(crate) mod digest;
pub(crate) mod zeroing;

#[cfg(test)]
mod tests;

pub use digest::{DigestKey, EnvDigest};

/// Resolves the environment of each process of an app, including its
/// secrets.
///
/// The source supplies every value a process receives, literal or secret,
/// because the plan holds names only. Two processes of one app can receive
/// different values for one name, such as `PORT`. A host process inherits
/// only `PATH` and `HOME` from the program that calls phase, so the source
/// also supplies any other inherited variable an app relies on, such as
/// `LANG`.
pub trait EnvironmentSource {
    /// Resolves every variable that `process` of `app` receives, before
    /// `deadline`. An optional variable without a value is left out of
    /// the environment's [`AppliedEnvironment::names`].
    ///
    /// # Errors
    ///
    /// Returns an [`EnvironmentError`] that names the variable and the
    /// resolver when a resolver cannot supply a value, for example because a
    /// 1Password vault is locked or the deadline passed.
    fn resolve(
        &self,
        app: &AppName,
        process: &ProcessName,
        deadline: Instant,
    ) -> Result<Box<dyn AppliedEnvironment>, EnvironmentError>;

    /// Resolves the variables of `process` of `app` that its plan names in
    /// [`ProcessPlan::compared`](crate::ProcessPlan::compared), before
    /// `deadline`. phase digests their values when it launches a host
    /// process, and digests them again at a later `up`, which restarts the
    /// process when one changed. phase ignores any other variable that the
    /// environment holds, and gives this environment to no process.
    ///
    /// phase also calls it for a process that it then leaves running. The
    /// provided method calls [`EnvironmentSource::resolve`], so a source
    /// that reads secrets must override it with one that reads none.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`EnvironmentSource::resolve`]. phase then
    /// leaves a running process as it is.
    fn resolve_compared(
        &self,
        app: &AppName,
        process: &ProcessName,
        deadline: Instant,
    ) -> Result<Box<dyn AppliedEnvironment>, EnvironmentError> {
        self.resolve(app, process, deadline)
    }
}

/// The resolved environment of one process, which can list its variables' names
/// and apply their values to a `Command`, and can never return a value.
///
/// A `Box<dyn AppliedEnvironment>` cannot be formatted:
///
/// ```compile_fail
/// fn show(environment: &dyn phase::AppliedEnvironment) -> String {
///     format!("{environment:?}")
/// }
/// ```
///
/// ```compile_fail
/// fn show(environment: &dyn phase::AppliedEnvironment) -> String {
///     format!("{environment}")
/// }
/// ```
///
/// and cannot be serialized:
///
/// ```compile_fail
/// fn write(environment: &dyn phase::AppliedEnvironment) -> String {
///     serde_json::to_string(environment).unwrap_or_default()
/// }
/// ```
pub trait AppliedEnvironment: Send {
    /// Returns the names of the variables, which are never secret.
    ///
    /// A variable whose name this set lacks is absent. The source leaves
    /// out a variable that the plan marks optional, in
    /// [`ProcessPlan::optional_env`](crate::ProcessPlan::optional_env),
    /// when it has no value for it, such as `LANG` when the caller's shell
    /// does not set it. phase then starts a host process with the variable
    /// unset, leaves the variable out of a container's service, and writes
    /// no secret file for it. For a required variable without a value the
    /// source returns an [`EnvironmentError`] from
    /// [`EnvironmentSource::resolve`] instead, and phase refuses an
    /// environment whose names lack a required variable with the same
    /// error, so the process never starts with it unset or empty.
    fn names(&self) -> BTreeSet<String>;

    /// Returns the earliest time at which one of the values expires, such as
    /// the end of a short-lived credential, or `None` when no value expires.
    /// phase resolves the environment again after this time before it
    /// restarts a process, and `status` shows a process whose values have
    /// expired.
    fn expires_at(&self) -> Option<SystemTime>;

    /// Returns a keyed hash of every name and value, such as HMAC-SHA-256
    /// or BLAKE3's keyed mode over the pairs in name order, with `key` as
    /// the key. phase compares digests to find a process whose environment
    /// changed, and keeps only the digest in the run record. Equal names
    /// and values give equal digests under one key, and the digest never
    /// reveals a value.
    ///
    /// phase does not call it. It compares [`AppliedEnvironment::digest_of`]
    /// instead, which leaves out the secrets.
    fn digest(&self, key: &[u8; 32]) -> [u8; 32];

    /// Returns phase's keyed digest of the variables `names` and their
    /// values, which phase keeps in place of the values to notice that one
    /// changed. For a container phase passes the names of a process's
    /// variables that its app's permissions do not name as secrets, and for
    /// a host process those of
    /// [`ProcessPlan::compared`](crate::ProcessPlan::compared), so a secret
    /// never reaches the digest. A name that [`AppliedEnvironment::names`] lacks counts
    /// as absent, which differs from an empty value.
    ///
    /// The digest is HMAC-SHA-256 under `key` over an encoding that phase
    /// defines, and this provided method reads each value through
    /// [`AppliedEnvironment::write_value`] into memory that it overwrites
    /// with zeros afterwards. An implementation has no reason to override
    /// it, and cannot make an [`EnvDigest`] of its own.
    ///
    /// # Errors
    ///
    /// Returns the error of [`AppliedEnvironment::write_value`] for a
    /// variable in `names` that the environment has, with its kind and a
    /// message that names the variable and no value. An environment that
    /// cannot write a value returns [`io::ErrorKind::Unsupported`], and
    /// phase then compares no value of the process.
    fn digest_of(&self, names: &BTreeSet<String>, key: &DigestKey) -> io::Result<EnvDigest> {
        digest::walk(self, names, key)
    }

    /// Sets each variable on `command` under the name that `reference`
    /// returns for the variable's own name. A variable for which `reference`
    /// returns `None` is left out.
    ///
    /// A container app uses this to set each value under a private
    /// reference, such as `MXV_ENV_postgres_1`, on its `docker compose up`
    /// child.
    fn apply_as(&self, command: &mut Command, reference: &dyn Fn(&str) -> Option<String>);

    /// Writes the bytes of the value of the variable `name` to `out`, and
    /// nothing else. phase calls it to deliver a container's secret as a
    /// file and, through [`AppliedEnvironment::digest_of`], to read a value
    /// that is not a secret for its digest. It buffers the bytes in memory
    /// that it overwrites with zeros afterwards, also when the buffer
    /// grows, writes a secret's bytes to the standard input of `docker
    /// exec`, and never logs, formats or stores them. The zeroing is best effort: the implementation, the operating
    /// system's pipe buffers and the `docker` program may keep copies of
    /// their own. An implementation must not log the value either.
    ///
    /// # Errors
    ///
    /// Returns [`io::ErrorKind::NotFound`] when the environment has no
    /// variable `name`, which phase never asks for an absent optional
    /// secret, the error of `out`, and, by default,
    /// [`io::ErrorKind::Unsupported`] for an environment that cannot write
    /// a value, which phase reports as a container secret it cannot
    /// deliver as a file, and for a value that is not a secret treats as
    /// a process whose values it cannot compare.
    fn write_value(&self, name: &str, out: &mut dyn io::Write) -> io::Result<()> {
        let _ = (name, out);
        Err(io::ErrorKind::Unsupported.into())
    }

    /// Sets each variable on `command` under its own name. A host process's
    /// keeper receives its environment this way.
    fn apply(&self, command: &mut Command) {
        self.apply_as(command, &|name| Some(name.to_owned()));
    }
}

/// The resolver that [`require`] names in its error: the environment
/// source as a whole, which returned an environment without a required
/// variable, or with one that phase gives no process.
const SOURCE: &str = "the environment source";

/// The reason of a [`require`] error, which holds no value.
#[derive(Debug)]
struct LeftOut;

impl fmt::Display for LeftOut {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(
            "the resolved environment does not name the variable, which the plan requires",
        )
    }
}

impl Error for LeftOut {}

/// The reason of a [`require`] error for a name that
/// [`is_loader_variable`] refuses, which holds no value.
#[derive(Debug)]
struct Refused;

impl fmt::Display for Refused {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("phase gives no process a variable whose name starts with LD_ or DYLD_")
    }
}

impl Error for Refused {}

/// Checks that `environment` names each variable of `required`, the
/// variables that a process receives and does not mark optional, and names
/// no variable that starts with `LD_` or `DYLD_`, whatever the plan
/// declares. phase
/// calls it wherever it applies a resolved environment: before a host
/// process's keeper starts, when a keeper resolves a fresh environment for
/// a restart, and before a container starts. A source that leaves out a
/// required variable therefore fails the start, and the process never runs
/// with the variable unset or empty.
///
/// # Errors
///
/// Returns an [`EnvironmentError`] that names the first variable that phase
/// gives no process, or else the first required variable that
/// `environment` lacks, and holds no value.
pub(crate) fn require<'n>(
    required: impl IntoIterator<Item = &'n String>,
    environment: &dyn AppliedEnvironment,
) -> Result<(), EnvironmentError> {
    let names = environment.names();
    if let Some(name) = names.iter().find(|name| is_loader_variable(name)) {
        return Err(EnvironmentError::new(
            name.clone(),
            SOURCE.to_owned(),
            Box::new(Refused),
        ));
    }
    match required.into_iter().find(|name| !names.contains(*name)) {
        Some(name) => Err(EnvironmentError::new(
            name.clone(),
            SOURCE.to_owned(),
            Box::new(LeftOut),
        )),
        None => Ok(()),
    }
}

/// Resolves the environment of `process` of `app` through `source` before
/// `deadline`, and checks it with [`require`].
///
/// # Errors
///
/// Returns the source's [`EnvironmentError`], or that of [`require`].
pub(crate) fn resolve_required(
    source: &dyn EnvironmentSource,
    app: &AppName,
    process: &crate::ProcessPlan,
    deadline: Instant,
) -> Result<Box<dyn AppliedEnvironment>, EnvironmentError> {
    let environment = source.resolve(app, &process.name, deadline)?;
    require(process.required_env(), environment.as_ref())?;
    Ok(environment)
}

/// Returns phase's keyed digest of the variables `names` of `environment`
/// under `key`, or `None` when the environment cannot write a value, as one
/// that predates [`AppliedEnvironment::write_value`] cannot.
///
/// # Errors
///
/// Returns why the environment could not write a value, which names the
/// variable and holds no value.
pub(crate) fn digest_values(
    environment: &dyn AppliedEnvironment,
    names: &BTreeSet<String>,
    key: &DigestKey,
) -> Result<Option<EnvDigest>, String> {
    match environment.digest_of(names, key) {
        Ok(digest) => Ok(Some(digest)),
        Err(error) if error.kind() == io::ErrorKind::Unsupported => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

/// A resolver could not supply the value of a variable. The error names the
/// variable and the resolver, and holds no value.
#[derive(Debug)]
pub struct EnvironmentError {
    /// The variable whose value is missing.
    variable: String,
    /// The resolver that could not supply it, such as `1password`.
    resolver: String,
    /// Why the resolver failed. It holds no value.
    source: Box<dyn Error + Send + Sync>,
}

impl EnvironmentError {
    /// Returns the error of `resolver` failing to supply `variable` because
    /// of `source`, which must hold no value of any variable.
    #[must_use]
    pub fn new(variable: String, resolver: String, source: Box<dyn Error + Send + Sync>) -> Self {
        Self {
            variable,
            resolver,
            source,
        }
    }

    /// Returns the name of the variable whose value is missing.
    #[must_use]
    pub fn variable(&self) -> &str {
        &self.variable
    }

    /// Returns the resolver that could not supply the value.
    #[must_use]
    pub fn resolver(&self) -> &str {
        &self.resolver
    }
}

impl fmt::Display for EnvironmentError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{} could not supply the variable {}",
            self.resolver, self.variable
        )
    }
}

impl Error for EnvironmentError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        Some(self.source.as_ref())
    }
}
