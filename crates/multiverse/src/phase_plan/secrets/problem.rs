//! Why a secret could not be read, in words of mxv's own that hold no
//! value, and what fixes it.

use std::io;
use std::path::PathBuf;

use phase::WorkspaceId;
use starmap_resolve::{ResolveProblem, SecretError};

use super::declared::Declared;
use super::{
    AskedSecret, Consumer, SECRET_WAIT, SecretSource, SourceFailure, Unlock, keychain_service,
    sources, spoken,
};
use crate::error::Error;
use crate::manifest::Manifest;

/// Why a unit did not start because of one of its secret variables.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SecretProblem {
    /// No person granted the unit the variable's reference, because no
    /// terminal could ask, `--no-input` was given, or the answer was not
    /// yes.
    NotGranted,
    /// The store could not give the value, or did not answer in time.
    Unavailable {
        /// Why, in a clause that holds no value.
        reason: String,
    },
    /// The manifest's `env` writes a value for the variable, which the
    /// unit's starmap file declares `source = "secret"`, so mxv neither
    /// reads the secret nor lets the value stand in for it.
    SetInManifest,
    /// The unit's starmap file or its approvals changed after mxv read its
    /// secrets and right before the start, so the values may not be the ones
    /// that the unit declares now.
    Changed,
    /// A `[secrets.*]` table's source that a person granted gave no value.
    Source(SourceFailure),
}

/// A unit that `up` left out, or a task that did not run, because of one of its
/// secret variables, which is required and declares no default.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct SecretFailure {
    /// The unit or the task.
    pub consumer: Consumer,
    /// The variable.
    pub variable: String,
    /// Where its value comes from.
    pub source: SecretSource,
    /// The file that chose its reference: the starmap file that declares
    /// it, or the workspace manifest whose `[deployed.*]` table gives it.
    pub file: PathBuf,
    /// What is wrong.
    pub problem: SecretProblem,
    /// The name of the manifest's `[secrets.*]` table that is named after
    /// the variable, in any case, or `None` when no table is. It holds the
    /// name and not the `sign_in`, because mxv never quotes a `sign_in` or
    /// sends the reader to one: a repository can write one that prints a
    /// secret, and no person approved it.
    pub sign_in_table: Option<String>,
    /// The Keychain item that holds the value of a secret without a bind,
    /// where a person saves it, or `None` for any other variable.
    pub keychain: Option<KeychainItem>,
    /// Every secret of the unit or task that no person granted, optional ones
    /// included, when `problem` is [`SecretProblem::NotGranted`], and
    /// otherwise none.
    pub missing: Vec<AskedSecret>,
}

/// The login Keychain item of a secret without a bind: a generic password
/// whose service and account these are.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct KeychainItem {
    /// The service, `starmap.mxv-<workspace id>`.
    pub service: String,
    /// The account, `<app>/<NAME>`, where the app is the unit's name when
    /// it is already lower case letters, digits and hyphens, and otherwise
    /// starmap's form of the name with a short hash of it after it.
    pub account: String,
}

impl KeychainItem {
    /// Returns the command that saves the item's value. `security` asks
    /// for the value when `-w` comes last, so it never reaches a command
    /// line.
    #[must_use]
    pub fn save_command(&self) -> String {
        format!(
            "security add-generic-password -U -s {} -a {} -w",
            self.service, self.account
        )
    }
}

/// Returns why `problem` left `declared` without a value, in a clause that
/// holds no value. `unlock` says whether a reference that timed out waited for
/// the unlock of 1Password.
pub(super) fn describe(problem: &ResolveProblem, declared: &Declared, unlock: &Unlock) -> String {
    let keychain = !matches!(declared.source, SecretSource::Reference { .. });
    let late = matches!(
        problem,
        ResolveProblem::Deadline | ResolveProblem::Secret(SecretError::Deadline)
    );
    if late
        && !keychain
        && let Some(reason) = unlock.not_unlocked()
    {
        return reason;
    }
    match problem {
        ResolveProblem::NoResolver if keychain && !cfg!(target_os = "macos") => {
            KEYCHAIN_ONLY_ON_MACOS.to_owned()
        }
        ResolveProblem::Secret(error) => describe_secret(error, keychain).to_owned(),
        ResolveProblem::Deadline => {
            format!("the stores did not answer within {}", spoken(SECRET_WAIT))
        }
        ResolveProblem::Unbound => "the login Keychain holds no value saved for it".to_owned(),
        ResolveProblem::NoResolver => "no store reads it".to_owned(),
        // A problem of providers or places, or one that a later
        // starmap-resolve adds, has no words of mxv's own.
        ResolveProblem::NoProvider(_)
        | ResolveProblem::Provider(_)
        | ResolveProblem::NoPlace(_)
        | _ => "starmap could not resolve it".to_owned(),
    }
}

/// The reason mxv gives for a generated or saved variable off macOS.
const KEYCHAIN_ONLY_ON_MACOS: &str =
    "the Keychain, which keeps generated and saved secrets, exists only on macOS";

/// Returns why `error` left a variable without a value, in words of mxv's
/// own that hold no value, no reference and no text of a store or a
/// program. `keychain` says whether the login Keychain keeps the variable.
fn describe_secret(error: &SecretError, keychain: bool) -> &'static str {
    match error {
        SecretError::Unsupported if keychain && !cfg!(target_os = "macos") => {
            KEYCHAIN_ONLY_ON_MACOS
        }
        SecretError::Locked => "the secret store is locked",
        SecretError::NotFound => "the secret store has no such item or field",
        SecretError::Denied => "access to the secret store was refused",
        SecretError::Unsupported => "no resolver handles this secret",
        SecretError::Deadline => "the secret store did not answer in time",
        // starmap-resolve reads the Keychain in-process, and its error
        // holds only the Security framework's text or fixed words. mxv
        // still names it in words of its own, so that a later
        // starmap-resolve cannot print more.
        SecretError::Program(_) if keychain => "the login Keychain could not return it",
        SecretError::Program(error) => describe_one_password(error),
        // This arm exists only because SecretError is #[non_exhaustive],
        // so mxv must match variants that a later starmap-resolve adds. Such
        // a variant may hold any text, so mxv never prints it.
        _ => "the secret store could not return it",
    }
}

/// Returns why the 1Password CLI left a variable without a value, as
/// `error` from starmap-resolve says, in words of mxv's own.
///
/// The words are chosen by the kind of `error` and, for output that `op`
/// should not have printed, by the fixed words that starmap-resolve starts
/// its own message with. Nothing of the message reaches the words, because
/// `op inject` copies one failure to every reference of its batch, and the
/// last line that `op` printed can quote another variable's reference. The
/// words name only commands that print no secret value, because `op read`
/// on another variable's good reference prints that secret's value.
fn describe_one_password(error: &io::Error) -> &'static str {
    // The spawn of `op` failed, which starmap-resolve passes on as the
    // error of the spawn.
    if error.kind() == io::ErrorKind::NotFound {
        return sources::NO_ONE_PASSWORD;
    }
    if error.kind() == io::ErrorKind::PermissionDenied {
        return "mxv could not start the 1Password CLI, `op`; check that the `op` on PATH is a program you can run";
    }
    if error.kind() != io::ErrorKind::InvalidData {
        return ONE_PASSWORD_FAILED;
    }
    let message = error.to_string();
    let says = |starts: &[&str]| starts.iter().any(|start| message.starts_with(start));
    if says(&[
        "op read printed text that is not UTF-8",
        "op inject printed text that is not UTF-8",
    ]) {
        "the 1Password CLI printed a value that is not UTF-8 text for this reference or another one read with it; check that each reference names a text field"
    } else if says(&["op read printed more than ", "op inject printed more than "]) {
        "the 1Password CLI printed more than mxv reads for one secret, 64 KiB, for this reference or another one read with it"
    } else if says(&["op inject printed output that does not hold each of its markers"]) {
        "the 1Password CLI printed output that mxv could not split into one value for each reference; update the 1Password CLI"
    } else {
        ONE_PASSWORD_FAILED
    }
}

/// The reason mxv gives when the 1Password CLI fails for a reason it does
/// not recognise. The checks it names print no field of an item in their
/// default table output: `op vault list` prints vault names, and `op item
/// list` prints item titles. With `--format json`, or with `OP_FORMAT=json`
/// set, `op item list` also prints each item's additional information,
/// which for a Login item is its username. It names no `op item get`,
/// because that command prints each field that is not of the concealed
/// type, and every field in JSON output or from an `op` older than 2.30.
const ONE_PASSWORD_FAILED: &str = "the 1Password CLI failed for this reference or another one read with it; check that the vault and item each reference names exist and that you can open them, with commands that print no field of an item in their default output, such as `op vault list` and `op item list --vault <vault>`";

/// Returns why the login Keychain refused to delete a workspace's items,
/// as `error` says, in words of mxv's own that hold no text of the
/// Keychain.
fn describe_forget(error: &SecretError) -> &'static str {
    match error {
        SecretError::Locked | SecretError::Denied | SecretError::Deadline => {
            describe_secret(error, true)
        }
        // This arm also takes the variants that a later starmap-resolve
        // adds, whose text mxv never prints.
        SecretError::NotFound | SecretError::Unsupported | SecretError::Program(_) | _ => {
            "the login Keychain could not delete them"
        }
    }
}

/// Returns the refusal of the Keychain to delete the items of the
/// workspace whose stable id is `id`, for `error`.
pub(super) fn keychain_refused(id: &WorkspaceId, error: &SecretError) -> Error {
    Error::KeychainRefused {
        service: keychain_service(id),
        reason: describe_forget(error).to_owned(),
    }
}

/// Returns the name of the `[secrets.*]` table of `manifest` that is named
/// after `variable`, in any case. It matches by name only, so a table that
/// belongs to another variable never names this one's sign-in.
pub(super) fn sign_in_table(manifest: &Manifest, variable: &str) -> Option<String> {
    manifest
        .secrets
        .keys()
        .find(|name| name.eq_ignore_ascii_case(variable))
        .cloned()
}
