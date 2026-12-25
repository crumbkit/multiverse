//! Constructors of failures whose types a program cannot build itself, so
//! that the tests of a program that prints them can read each one. mxv's
//! check of its next steps is the first. A command builds each of these
//! failures where it finds the fault, and never here.

use std::path::PathBuf;

use crate::needs::{Check, CheckFailure};
use crate::phase_plan::secrets::{KeychainItem, SecretFailure, SecretProblem, SecretSource};
use crate::{ManifestError, ManifestProblem, RenamedVolume};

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
    /// Returns the failure of `variable` of `unit`, whose value comes from
    /// `source`, with no file, table or Keychain item.
    #[doc(hidden)]
    #[must_use]
    pub const fn new(
        unit: String,
        variable: String,
        source: SecretSource,
        problem: SecretProblem,
    ) -> Self {
        Self {
            unit,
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
