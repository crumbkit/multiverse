//! The combined grant files, which one yes for a workspace of several
//! checkouts wrote for all of its repositories together. No host writes them
//! any more: each repository has a file of its own. This module lets the old
//! files count beside the files of one repository, and lets a revoke remove
//! them, so that it can be deleted once no such file is left.
//!
//! An old entry whose `from` names a checkout covers the app of that
//! checkout's repository, everywhere. Its name loses the prefix that the same
//! file records for the repository, and covers nothing unless exactly one of
//! the repository's prefixes fits. An entry whose `from` is `"workspace"`
//! covers only the workspace manifest of the combination that the file names,
//! which a host adds with [`Grants::with_workspace_entry`]. An entry without
//! `from` covers nothing, and neither does a file that cannot be read or whose
//! name was not made from what it holds.
//!
//! Nothing copies an old entry into another file, so a revoke that removes the
//! old file removes the approval.

use std::io::{self, Read as _};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;

use super::file::{self, MOST_GRANTS_BYTES, unreadable};
use super::removal::remove_or_note;
use super::{
    Asked, Entry, GRANTS_DIR, Grant, GrantPlace, GrantScope, Grants, Revoked, SECRETS_EXTENSION,
    SecretGrants, secrets, secrets_path,
};
use crate::error::PhaseError;
use crate::name::AppName;
use crate::record::store;

#[cfg(test)]
mod tests;

/// The start of the name of an entry that is no app's but a task's, which mxv
/// wrote without the prefix of its checkout. A checkout in a folder such as
/// `mxv` has a prefix that fits it, and without this rule the approval of a
/// task would cover an app.
const TASK_NAME: &str = "mxv-task-";

/// What a combined file says about the repositories it is of. It ignores every
/// other field, so that a revoke finds a file whose entries it cannot read.
#[derive(Deserialize)]
struct Named {
    /// The source directories.
    paths: Vec<PathBuf>,
    /// The checkouts, none in a file written before folders were recorded.
    #[serde(default)]
    checkouts: Vec<NamedCheckout>,
}

/// One checkout of a combined file.
#[derive(Deserialize)]
struct NamedCheckout {
    /// Its source directory.
    source: PathBuf,
    /// The prefix of its app names.
    prefix: String,
}

/// A combined file that names one repository.
struct Combined {
    /// The file.
    path: PathBuf,
    /// Its name without its extension.
    stem: String,
    /// What it is of.
    named: Named,
}

/// The two kinds of grant file.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// The permission grant.
    Permissions,
    /// The secret grant.
    Secrets,
}

impl Kind {
    /// Returns the stem of the file name `name` when it names a file of this
    /// kind.
    fn stem(self, name: &str) -> Option<&str> {
        let secrets = name
            .strip_suffix(SECRETS_EXTENSION)
            .and_then(|stem| stem.strip_suffix('.'));
        match self {
            Self::Secrets => secrets,
            Self::Permissions if secrets.is_some() => None,
            Self::Permissions => name.strip_suffix(".json"),
        }
    }
}

/// The combined files of one kind that name a repository, and the first file
/// or directory that could not be opened, which may be one more.
#[derive(Default)]
struct Found {
    /// The files, in name order.
    files: Vec<Combined>,
    /// The path and the failure of each, in name order.
    unread: Vec<(PathBuf, PhaseError)>,
}

impl Combined {
    /// Returns the scope that the file is of, or `None` when its name was not
    /// made from the paths and checkouts that it holds, as a file that was
    /// copied or edited.
    fn scope(&self) -> Option<GrantScope> {
        let (label, _) = self.stem.rsplit_once('-')?;
        let checkouts = self.named.checkouts.iter();
        let scope = GrantScope::new(label, self.named.paths.iter().cloned()).with_checkouts(
            checkouts.map(|checkout| (checkout.source.clone(), checkout.prefix.clone())),
        );
        (scope.stem() == self.stem).then_some(scope)
    }
}

/// Returns the one repository of `scope`, or `None` for a scope of several
/// repositories or with checkouts, whose own file is a combined one.
fn only_source(scope: &GrantScope) -> Option<&Path> {
    match scope.paths() {
        [source] if scope.checkouts().is_empty() => Some(source),
        _ => None,
    }
}

/// Returns the bytes of `path`, or `None` when nothing is there or it holds
/// more than any grant file may.
fn bytes_of(path: &Path) -> io::Result<Option<Vec<u8>>> {
    let file = match store::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let mut bytes = Vec::new();
    file.take(MOST_GRANTS_BYTES + 1).read_to_end(&mut bytes)?;
    let fits = u64::try_from(bytes.len()).is_ok_and(|length| length <= MOST_GRANTS_BYTES);
    Ok(fits.then_some(bytes))
}

/// Returns the combined files of `kind` under `state_dir` that name the
/// repository `source`. A file that holds no JSON of a grant file names none.
fn found(state_dir: &Path, source: &Path, kind: Kind) -> Found {
    let dir = state_dir.join(GRANTS_DIR);
    let mut found = Found::default();
    let listed = store::read_dir(&dir).and_then(Iterator::collect::<io::Result<Vec<_>>>);
    let listed = match listed {
        Ok(listed) => listed,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return found,
        Err(error) => {
            let failure = unreadable(&dir, error.to_string());
            found.unread.push((dir, failure));
            return found;
        }
    };
    for entry in listed {
        let name = entry.file_name();
        let Some(stem) = name.to_str().and_then(|name| kind.stem(name)) else {
            continue;
        };
        let path = entry.path();
        let bytes = match bytes_of(&path) {
            Ok(Some(bytes)) => bytes,
            Ok(None) => continue,
            Err(error) => {
                let failure = unreadable(&path, error.to_string());
                found.unread.push((path, failure));
                continue;
            }
        };
        let Ok(named) = serde_json::from_slice::<Named>(&bytes) else {
            continue;
        };
        let combined = named.paths.len() > 1 || !named.checkouts.is_empty();
        let mut sources = named.checkouts.iter().map(|checkout| &checkout.source);
        if combined
            && (sources.any(|one| one == source) || named.paths.iter().any(|one| one == source))
        {
            found.files.push(Combined {
                stem: stem.to_owned(),
                path,
                named,
            });
        }
    }
    found
        .files
        .sort_by(|left, right| left.path.cmp(&right.path));
    found.unread.sort_by(|left, right| left.0.cmp(&right.0));
    found
}

/// Returns the name that the repository `source` gives the app of the entry
/// `app` of a file whose checkouts are `checkouts`, or `None` when not exactly
/// one prefix of `source` fits.
fn own_name(checkouts: &[(PathBuf, String)], source: &Path, app: &AppName) -> Option<AppName> {
    let name = app.as_str();
    if name.starts_with(TASK_NAME) {
        return Some(app.clone());
    }
    let prefixes = checkouts.iter().filter(|(checkout, _)| checkout == source);
    let mut fits = prefixes.filter_map(|(_, prefix)| {
        let own = name.strip_prefix(prefix.as_str())?.strip_prefix('-')?;
        (!own.is_empty()).then_some(own)
    });
    match (fits.next(), fits.next()) {
        (Some(own), None) => own.parse().ok(),
        _ => None,
    }
}

/// Reports whether `from` is the checkout of the repository `source`.
fn is_of(from: Option<&GrantPlace>, source: &Path) -> bool {
    matches!(from, Some(GrantPlace::Checkout(checkout)) if checkout == source)
}

/// Returns `own`, the grants that the file of `scope` holds, with what the
/// combined files under `state_dir` hold for the same repository.
pub(super) fn with_permissions(
    state_dir: &Path,
    scope: &GrantScope,
    own: Option<Grants>,
) -> Option<Grants> {
    let Some(source) = only_source(scope) else {
        return own;
    };
    let mut grants = own;
    for combined in found(state_dir, source, Kind::Permissions).files {
        let Some(scope) = combined.scope() else {
            continue;
        };
        let Ok(Some(old)) = file::read(state_dir, &scope) else {
            continue;
        };
        for (app, entry) in old.apps {
            if is_of(entry.from.as_ref(), source)
                && let Some(app) = own_name(scope.checkouts(), source, &app)
            {
                grants.get_or_insert_default().add(app, entry.grant);
            }
        }
    }
    grants
}

/// Returns `own`, the secret grants that the file of `scope` holds, with what
/// the combined files under `state_dir` hold for the same repository.
pub(super) fn with_secrets(
    state_dir: &Path,
    scope: &GrantScope,
    own: Option<SecretGrants>,
) -> Option<SecretGrants> {
    let Some(source) = only_source(scope) else {
        return own;
    };
    let mut grants = own;
    for combined in found(state_dir, source, Kind::Secrets).files {
        let Some(scope) = combined.scope() else {
            continue;
        };
        let Ok(Some(old)) = secrets::read_secrets(state_dir, &scope) else {
            continue;
        };
        for (app, mut entries) in old.apps {
            entries.retain(|entry| is_of(entry.from.as_ref(), source));
            if entries.is_empty() {
                continue;
            }
            if let Some(app) = own_name(scope.checkouts(), source, &app) {
                grants.get_or_insert_default().add(app, entries);
            }
        }
    }
    grants
}

/// Reports which kinds of combined file under `state_dir` name the repository
/// of `scope`. A kind of which a file cannot be opened counts as held, so the
/// caller still asks and a revoke still runs.
pub(super) fn held(state_dir: &Path, scope: &GrantScope) -> Revoked {
    let Some(source) = only_source(scope) else {
        return Revoked::default();
    };
    let holds = |kind| {
        let found = found(state_dir, source, kind);
        !found.files.is_empty() || !found.unread.is_empty()
    };
    Revoked {
        permissions: holds(Kind::Permissions),
        secrets: holds(Kind::Secrets),
    }
}

/// Removes each combined file under `state_dir` that names the repository of
/// `scope`, each while it holds that file's lock, waiting at most `wait`. It
/// returns which kinds it removed, and adds to `failed` the failure of each file
/// that could not be opened or removed. The caller removes the repository's own
/// two files by name, so one of them that cannot be opened is no failure here.
///
/// # Errors
///
/// Returns [`PhaseError::GrantsBusy`] when another grant holds a lock. The files
/// before that one are removed.
pub(super) fn remove(
    state_dir: &Path,
    scope: &GrantScope,
    wait: Duration,
    failed: &mut Vec<PhaseError>,
) -> Result<Revoked, PhaseError> {
    let mut removed = Revoked::default();
    let Some(source) = only_source(scope) else {
        return Ok(removed);
    };
    for kind in [Kind::Permissions, Kind::Secrets] {
        let found = found(state_dir, source, kind);
        for file in found.files {
            // The lock of a file stands beside it, and its name ends with
            // `.lock` in place of the `.json` of a permission grant.
            let lock = match kind {
                Kind::Permissions => file.path.with_file_name(format!("{}.lock", file.stem)),
                Kind::Secrets => file
                    .path
                    .with_file_name(format!("{}.{SECRETS_EXTENSION}.lock", file.stem)),
            };
            let gone = remove_or_note(&file.path, &lock, wait, failed)?;
            match kind {
                Kind::Permissions => removed.permissions |= gone,
                Kind::Secrets => removed.secrets |= gone,
            }
        }
        let own = match kind {
            Kind::Permissions => super::path(state_dir, scope),
            Kind::Secrets => secrets_path(state_dir, scope),
        };
        let others = found.unread.into_iter().filter(|(path, _)| *path != own);
        failed.extend(others.map(|(_, failure)| failure));
    }
    Ok(removed)
}

impl Grants {
    /// Adds `grant` to what these grants hold for `app`.
    fn add(&mut self, app: AppName, grant: Grant) {
        let grant = match self.apps.remove(&app) {
            Some(held) => held.grant.with(&Asked::New(grant)),
            None => grant,
        };
        self.apps.insert(app, Entry::new(None, grant));
    }

    /// Returns these grants, of one repository, with what `combined` holds for
    /// the app `app` that the workspace's own manifest declares. `combined` are
    /// the grants of exactly the checkouts of that workspace, so the entry
    /// counts only in the combination it was given for. A host uses the result
    /// for that app alone, because another app of the same name, which a
    /// checkout declares, has no share in the entry.
    #[must_use]
    pub fn with_workspace_entry(&self, app: &AppName, combined: &Self) -> Self {
        let mut grants = self.clone();
        if combined.placed
            && let Some(entry) = combined.entry_from(app, Some(&GrantPlace::Workspace))
        {
            grants.add(app.clone(), entry.grant.clone());
        }
        grants
    }
}

impl SecretGrants {
    /// Adds `entries` to those of `app`, which then name no checkout.
    fn add(&mut self, app: AppName, entries: Vec<secrets::SecretEntry>) {
        let entries = entries.into_iter().map(|mut entry| {
            entry.from = None;
            entry
        });
        self.apps.entry(app).or_default().extend(entries);
    }

    /// Returns these secret grants, of one repository, with what `combined`
    /// holds for the app `app` that the workspace's own manifest declares, as
    /// [`Grants::with_workspace_entry`] does for permissions.
    #[must_use]
    pub fn with_workspace_entry(&self, app: &AppName, combined: &Self) -> Self {
        let mut grants = self.clone();
        if combined.placed
            && let Some(entries) = combined.apps.get(app)
        {
            let of_workspace =
                |entry: &&secrets::SecretEntry| entry.from.as_ref() == Some(&GrantPlace::Workspace);
            let entries = entries.iter().filter(of_workspace).cloned().collect();
            grants.add(app.clone(), entries);
        }
        grants
    }
}
