//! The keeper's specification, which the engine writes to the keeper's
//! standard input, and the handshake line and the end line, which the
//! keeper writes to its standard output. None holds an environment value.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, Read, Write};
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::engine::keeper::MOST_SPEC_BYTES;
use crate::plan::restart::{Restart, Stop};
use crate::printable::in_quotes;
use crate::record::run::{Ended, HostProcess};
use crate::sandbox::SandboxSpec;

/// The version of the specification.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum SpecSchema {
    /// `phase/keeper/v1`.
    #[serde(rename = "phase/keeper/v1")]
    V1,
}

/// What a keeper runs and how it supervises it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct KeeperSpec {
    /// The specification's version.
    schema: SpecSchema,
    /// The app's command, with `{program}` already replaced. It is not
    /// empty.
    pub(crate) run: Vec<String>,
    /// The directory the app starts in.
    pub(crate) cwd: PathBuf,
    /// The app's log file, which the keeper creates when it does not exist.
    pub(crate) log: PathBuf,
    /// When the keeper restarts the app.
    pub(crate) restart: Restart,
    /// How the keeper stops the app.
    pub(crate) stop: Stop,
    /// How long the keeper waits after `KILL`.
    #[serde(rename = "kill_wait_ms", with = "crate::millis")]
    pub(crate) kill_wait: Duration,
    /// When a value of the environment expires, in milliseconds since the
    /// Unix epoch, or `None` when none expires.
    pub(crate) expires_at_ms: Option<u64>,
    /// How many times earlier keepers of this process restarted it, which
    /// counts toward the policy's most restarts.
    pub(crate) restarts: u32,
    /// The variables that the keeper and its app inherit from the caller,
    /// which are only ever `PATH` and `HOME` and are never secret. The
    /// keeper sets them on the app on every start.
    pub(crate) inherited: BTreeMap<String, String>,
    /// The names of the variables of the environment that the engine
    /// resolved and gave the keeper, which the keeper passes on to the
    /// app's first start. The spawn side fills them in.
    #[serde(default)]
    pub(crate) resolved: BTreeSet<String>,
    /// The names of the variables that the app requires: those its plan
    /// names and does not mark optional. A fresh environment for a restart
    /// that lacks one counts as one that could not be resolved.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub(crate) required: BTreeSet<String>,
    /// The start grace of an app whose process has no readiness probe, in
    /// milliseconds, or `None` when it has a probe. The keeper records a
    /// restarted app without a probe as ready once it has run this long.
    /// A keeper does not run a readiness probe, so an app that has one
    /// counts as not ready after a restart until phase starts it again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) ready_after_ms: Option<u64>,
    /// The sandbox that the keeper starts the app under, through the
    /// launcher, or `None` to start the app unsandboxed. It holds paths
    /// and ports, never an environment value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) sandbox: Option<SandboxSpec>,
}

/// The only variables that a keeper and its app inherit from the caller.
pub(crate) const INHERITED: [&str; 2] = ["PATH", "HOME"];

/// The specification names an inherited variable other than `PATH` and
/// `HOME`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct NotInherited(pub(crate) String);

impl std::fmt::Display for NotInherited {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "the inherited variable {} is neither PATH nor HOME",
            self.0
        )
    }
}

/// Returns the first name of `inherited` other than `PATH` and `HOME`.
pub(crate) fn check_inherited(inherited: &BTreeMap<String, String>) -> Result<(), NotInherited> {
    match inherited
        .keys()
        .find(|name| !INHERITED.contains(&name.as_str()))
    {
        Some(name) => Err(NotInherited(name.clone())),
        None => Ok(()),
    }
}

impl KeeperSpec {
    /// Returns the specification of an app that runs `run` in `cwd`, logs
    /// to `log`, restarts under `restart`, stops with `stop`, and has
    /// `kill_wait` after `KILL`, with no expiry and no earlier restarts.
    pub(crate) const fn new(
        run: Vec<String>,
        cwd: PathBuf,
        log: PathBuf,
        restart: Restart,
        stop: Stop,
        kill_wait: Duration,
    ) -> Self {
        Self {
            schema: SpecSchema::V1,
            run,
            cwd,
            log,
            restart,
            stop,
            kill_wait,
            expires_at_ms: None,
            restarts: 0,
            inherited: BTreeMap::new(),
            resolved: BTreeSet::new(),
            required: BTreeSet::new(),
            ready_after_ms: None,
            sandbox: None,
        }
    }

    /// Returns this specification with the app started under `sandbox`.
    pub(crate) fn sandboxed(mut self, sandbox: SandboxSpec) -> Self {
        self.sandbox = Some(sandbox);
        self
    }

    /// Returns this specification of an app that has no readiness probe
    /// and counts as ready once it has run for `grace`, or of an app that
    /// has a probe when `grace` is `None`.
    pub(crate) fn ready_after(mut self, grace: Option<Duration>) -> Self {
        self.ready_after_ms =
            grace.map(|grace| u64::try_from(grace.as_millis()).unwrap_or(u64::MAX));
        self
    }

    /// Returns the start grace after which a restarted app without a
    /// readiness probe counts as ready, or `None` when it has a probe.
    pub(crate) fn ready_grace(&self) -> Option<Duration> {
        self.ready_after_ms.map(Duration::from_millis)
    }

    /// Returns this specification with the environment expiring at
    /// `expires_at`, as [`crate::AppliedEnvironment::expires_at`] reports.
    pub(crate) fn expiring(mut self, expires_at: Option<SystemTime>) -> Self {
        self.expires_at_ms = expires_at.map(|time| {
            time.duration_since(UNIX_EPOCH).map_or(0, |since| {
                u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
            })
        });
        self
    }

    /// Returns this specification with `inherited` as the variables that
    /// the keeper and its app inherit from the caller.
    ///
    /// # Errors
    ///
    /// Returns [`NotInherited`] when `inherited` names a variable other
    /// than `PATH` and `HOME`.
    pub(crate) fn inheriting(
        mut self,
        inherited: BTreeMap<String, String>,
    ) -> Result<Self, NotInherited> {
        check_inherited(&inherited)?;
        self.inherited = inherited;
        Ok(self)
    }

    /// Returns this specification with `required` as the variables that
    /// every environment of the app must name.
    pub(crate) fn requiring(mut self, required: BTreeSet<String>) -> Self {
        self.required = required;
        self
    }

    /// Returns this specification counting `restarts` earlier restarts.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "`up` and `restart` start each keeper with no earlier restarts, and only the keeper's tests count them"
        )
    )]
    pub(crate) const fn after_restarts(mut self, restarts: u32) -> Self {
        self.restarts = restarts;
        self
    }

    /// Returns when a value of the environment expires, or `None`.
    pub(crate) fn expires_at(&self) -> Option<SystemTime> {
        self.expires_at_ms
            .map(|millis| UNIX_EPOCH + Duration::from_millis(millis))
    }
}

/// Returns why `resolved` holds a name that is not a variable the keeper
/// may pass on: an empty name, a name that holds `=` or NUL, or `PATH` or
/// `HOME`, which the specification sets itself.
pub(crate) fn check_resolved(resolved: &BTreeSet<String>) -> Result<(), String> {
    for name in resolved {
        if name.is_empty() || name.contains(['=', '\0']) {
            return Err(format!(
                "the resolved name {name} is not a variable name",
                name = in_quotes(&name)
            ));
        }
        if INHERITED.contains(&name.as_str()) {
            return Err(format!(
                "the resolved name {name} is one the specification sets itself"
            ));
        }
    }
    Ok(())
}

/// The line that the engine writes after the specification, once the run
/// record names the keeper. The keeper starts no app before it reads it.
pub(crate) const GO: &str = "go";

/// Reads the specification, which is one line of at most
/// [`MOST_SPEC_BYTES`] bytes, from `input`, and leaves the lines after it
/// in `input`.
///
/// # Errors
///
/// Returns why the specification cannot be read, which holds no value of
/// the environment.
pub(crate) fn read_spec(input: &mut impl BufRead) -> Result<KeeperSpec, String> {
    let mut bytes = Vec::new();
    input
        .take(MOST_SPEC_BYTES + 2)
        .read_until(b'\n', &mut bytes)
        .map_err(|error| format!("the specification cannot be read: {error}"))?;
    // The newline that ends the line does not count toward the limit.
    if bytes.last() == Some(&b'\n') {
        bytes.pop();
    }
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > MOST_SPEC_BYTES {
        return Err(format!(
            "the specification holds more than {MOST_SPEC_BYTES} bytes"
        ));
    }
    let spec: KeeperSpec = serde_json::from_slice(&bytes)
        .map_err(|error| format!("the specification is not valid: {error}"))?;
    if spec.run.is_empty() {
        return Err("the specification's command is empty".to_owned());
    }
    check_inherited(&spec.inherited).map_err(|error| error.to_string())?;
    check_resolved(&spec.resolved)?;
    Ok(spec)
}

/// The engine closed the keeper's standard input, or wrote something other
/// than [`GO`], before the keeper was told to start the app.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Withheld;

/// Reads the line after the specification, and returns once it is
/// [`GO`].
///
/// # Errors
///
/// Returns [`Withheld`] when the input ends, cannot be read, or holds
/// another line.
pub(crate) fn read_go(input: &mut impl BufRead) -> Result<(), Withheld> {
    let mut line = String::new();
    match input.take(GO.len() as u64 + 2).read_line(&mut line) {
        Ok(_) if line.trim_end() == GO => Ok(()),
        _ => Err(Withheld),
    }
}

/// The text that starts the handshake line. The engine skips any line
/// before it, because the test harness that runs keepers in phase's own
/// tests prints a header first.
pub(crate) const HANDSHAKE_PREFIX: &str = "phase-keeper/v1 ";

/// What a keeper tells the engine once its app has started or failed to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub(crate) enum Handshake {
    /// The app process exists. The keeper writes this line as soon as it
    /// has started the app and read its start time, before it queues the
    /// record of the start, so an engine that gives up on the keeper can
    /// still name the app. A `Started`, `Unstartable` or `Refused` line
    /// follows.
    Spawned(HostProcess),
    /// The app started and the keeper recorded it.
    Started(StartedApp),
    /// The keeper could not start the app, for this reason.
    Unstartable(String),
    /// The keeper's specification could not be read, for this reason.
    Refused(String),
}

/// A keeper whose app started: the keeper's own process group, and the
/// app's process.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct StartedApp {
    /// The keeper's process group, which the engine records.
    pub(crate) keeper_group: u32,
    /// The app's process.
    pub(crate) app: HostProcess,
}

/// Writes `handshake` to `output` as one line. A failed write is ignored,
/// because the engine that reads it reports a missing handshake.
pub(crate) fn write_handshake(mut output: impl Write, handshake: &Handshake) {
    let Ok(json) = serde_json::to_string(handshake) else {
        return;
    };
    let line = format!("{HANDSHAKE_PREFIX}{json}\n");
    let _ = output
        .write_all(line.as_bytes())
        .and_then(|()| output.flush());
}

/// What a keeper tells the engine once the first start of its app has
/// ended: how it ended. The keeper writes it after the handshake line,
/// with the same prefix, and writes it once.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct EndLine {
    /// How the app ended.
    pub(crate) ended: Ended,
}

/// Writes `ended` to `output` as one end line. A failed write is ignored,
/// because an engine that no longer reads the line has stopped waiting
/// for it.
pub(crate) fn write_end(mut output: impl Write, ended: Ended) {
    let Ok(json) = serde_json::to_string(&EndLine { ended }) else {
        return;
    };
    let line = format!("{HANDSHAKE_PREFIX}{json}\n");
    let _ = output
        .write_all(line.as_bytes())
        .and_then(|()| output.flush());
}

/// Returns the keeper's process group.
pub(super) fn keeper_group() -> u32 {
    rustix::process::getpgrp()
        .as_raw_nonzero()
        .get()
        .unsigned_abs()
}
