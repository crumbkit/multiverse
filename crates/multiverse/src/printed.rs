//! Constructors of failures whose types a program cannot build itself, so
//! that the tests of a program that prints them can read each one. mxv's
//! check of its next steps is the first. A command builds each of these
//! failures where it finds the fault, and never here.

use std::path::PathBuf;

use crate::needs::{Check, CheckFailure};
use crate::phase_plan::secrets::{
    Consumer, KeychainItem, SecretFailure, SecretProblem, SecretSource, TaskConsumer,
};
use crate::{ManifestError, ManifestProblem, RenamedVolume, TaskName};

impl ManifestError {
    /// Returns the error of `problem` on the line `line` of the manifest at
    /// `path`.
    #[doc(hidden)]
    #[must_use]
    pub const fn new(path: PathBuf, line: Option<usize>, problem: ManifestProblem) -> Self {
        Self {
            path,
            line,
            problem,
        }
    }
}

impl SecretFailure {
    /// Returns the failure of `variable` of `consumer`, whose value comes from
    /// `source`, with no file, table or Keychain item.
    #[doc(hidden)]
    #[must_use]
    pub const fn new(
        consumer: Consumer,
        variable: String,
        source: SecretSource,
        problem: SecretProblem,
    ) -> Self {
        Self {
            consumer,
            variable,
            source,
            file: PathBuf::new(),
            problem,
            sign_in_table: None,
            keychain: None,
            missing: Vec::new(),
        }
    }
}

impl TaskConsumer {
    /// Returns the task `name` of a workspace with one checkout, in the folder
    /// `checkout`, or `None` when `name` is no task's name.
    #[doc(hidden)]
    #[must_use]
    pub fn named(name: &str, checkout: Option<String>) -> Option<Self> {
        Self::new(TaskName::new(name).ok()?, checkout, false, false).ok()
    }
}

impl KeychainItem {
    /// Returns the item of `service` and `account`.
    #[doc(hidden)]
    #[must_use]
    pub const fn new(service: String, account: String) -> Self {
        Self { service, account }
    }
}

impl CheckFailure {
    /// Returns the failure of `check` for `unit` and `variable`, because of
    /// `reason`.
    #[doc(hidden)]
    #[must_use]
    pub const fn new(check: Check, unit: String, variable: Option<String>, reason: String) -> Self {
        Self {
            check,
            unit,
            variable,
            reason,
        }
    }
}

impl RenamedVolume {
    /// Returns the volume `volume` of an `mxv.toml`, whose docker volume
    /// `old` becomes `new` with `labels`.
    #[doc(hidden)]
    #[must_use]
    pub const fn new(volume: String, old: String, new: String, labels: Vec<String>) -> Self {
        Self {
            volume,
            old,
            new,
            labels,
        }
    }
}
