//! What an archive keeps of one checkout, and the references that hold it.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::foreign::below_a_host;
use super::read::stays_inside;
use crate::archive::{ArchivedOrigin, HEAD_PIN};
use crate::backend::RefHolder;
use crate::host::Host;
use crate::printable::in_quotes;

/// One checkout of an archived workspace.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ArchivedCheckout {
    /// The checkout's folder in the workspace's directory.
    pub folder: String,
    /// The checkout's directory.
    pub path: PathBuf,
    /// The top-level directory of the person's repository.
    pub source: PathBuf,
    /// The URL of the checkout's `origin`, without a password, and without
    /// a user name unless it is an SSH URL, or `None` when it has no origin.
    pub origin: Option<ArchivedOrigin>,
    /// The branch that the checkout had checked out, or the branch that it
    /// was created on when `detached` is set.
    pub branch: String,
    /// Whether the checkout's `HEAD` was detached from every branch.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub detached: bool,
    /// The remote branch that the workspace's branch started from, such as
    /// `refs/remotes/origin/main`.
    pub base: String,
    /// The branch on the remote that the checkout's branch tracked, such as
    /// `refs/heads/triage`, or `None` when it tracked none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upstream: Option<String>,
    /// The remote that `upstream` lies on, or `None` when the branch tracked
    /// none or the record is older than this field, which means `origin`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upstream_remote: Option<String>,
    /// The commit that the checkout's `HEAD` named.
    pub commit: String,
    /// The bare mirror that holds a clone's pin, or `None` for a worktree.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mirror: Option<PathBuf>,
    /// The reference that keeps the commit.
    pub pin: String,
    /// The commits of `HEAD` that no remote branch of `origin` held when the
    /// workspace was archived, which exist only on this machine.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub local_only: Vec<String>,
    /// The git state besides `HEAD` that the archive keeps on pins below
    /// the checkout's pin directory. A record of version 1 has none.
    #[serde(default, skip_serializing_if = "Kept::is_empty")]
    pub kept: Kept,
}

/// The uncommitted work of a checkout, as two commits that only the
/// archive's pins name.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct KeptWip {
    /// The commit of the index, pinned as `wip-index`, whose parent is
    /// `HEAD`.
    pub index: String,
    /// The commit of the working files, pinned as `wip`, whose parents are
    /// `HEAD` and `index`.
    pub worktree: String,
}

/// A stash entry that an archive keeps.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct KeptStash {
    /// The stash's commit.
    pub commit: String,
    /// The message of its entry, which the restore gives it again.
    pub message: String,
}

/// The git state of a checkout that an archive keeps besides `HEAD`, each
/// piece on a pin of its own below the checkout's pin directory.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Kept {
    /// The uncommitted work, or `None` when the checkout had none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wip: Option<KeptWip>,
    /// Each stash entry, oldest first, pinned as `stash/<n>`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stashes: Vec<KeptStash>,
    /// Each local branch besides the checkout's own, by name, with its
    /// commit, pinned as `branches/<name>`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub branches: BTreeMap<String, String>,
    /// Each tag that `origin` does not hold, by name, with the object it
    /// names, pinned as `tags/<name>`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub tags: BTreeMap<String, String>,
    /// Each per-worktree reference, by its name below `refs/worktree/`,
    /// with the object it names, pinned as `worktree/<name>`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub worktree: BTreeMap<String, String>,
    /// Each commit that `origin` does not hold and no other kept reference
    /// reaches, pinned as `orphans/<commit>`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub orphans: Vec<String>,
}

impl Kept {
    /// Reports whether the archive keeps nothing besides `HEAD`.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// Returns each pin of what is kept, below `dir`, the checkout's pin
    /// directory, as its reference and the object that it names.
    #[must_use]
    pub fn pins(&self, dir: &str) -> Vec<(String, String)> {
        let mut pins = Vec::new();
        if let Some(wip) = &self.wip {
            pins.push((format!("{dir}/wip-index"), wip.index.clone()));
            pins.push((format!("{dir}/wip"), wip.worktree.clone()));
        }
        for (place, stash) in self.stashes.iter().enumerate() {
            pins.push((format!("{dir}/stash/{place}"), stash.commit.clone()));
        }
        let named = [
            ("branches", &self.branches),
            ("tags", &self.tags),
            ("worktree", &self.worktree),
        ];
        for (kind, names) in named {
            pins.extend(
                names
                    .iter()
                    .map(|(name, object)| (format!("{dir}/{kind}/{name}"), object.clone())),
            );
        }
        pins.extend(
            self.orphans
                .iter()
                .map(|commit| (format!("{dir}/orphans/{commit}"), commit.clone())),
        );
        pins
    }

    /// Returns every object that a pin of what is kept names, besides the
    /// uncommitted work.
    #[must_use]
    pub fn references(&self) -> Vec<String> {
        let mut objects: Vec<String> = self
            .stashes
            .iter()
            .map(|stash| stash.commit.clone())
            .collect();
        for names in [&self.branches, &self.tags, &self.worktree] {
            objects.extend(names.values().cloned());
        }
        objects
    }

    /// Returns every commit that a restore needs: the commits of the
    /// uncommitted work, of each stash, branch and per-worktree reference,
    /// and each orphan. A tag can name an object other than a commit, so
    /// tags are left out.
    #[must_use]
    pub fn commits(&self) -> Vec<String> {
        let mut commits: Vec<String> = self
            .wip
            .iter()
            .flat_map(|wip| [wip.index.clone(), wip.worktree.clone()])
            .collect();
        commits.extend(self.stashes.iter().map(|stash| stash.commit.clone()));
        for names in [&self.branches, &self.worktree] {
            commits.extend(names.values().cloned());
        }
        commits.extend(self.orphans.iter().cloned());
        commits
    }

    /// Returns the first name of a branch, a tag or a per-worktree
    /// reference that would not stay below the reference it is joined to.
    pub(super) fn escaping_name(&self) -> Option<&str> {
        [&self.branches, &self.tags, &self.worktree]
            .into_iter()
            .flat_map(BTreeMap::keys)
            .map(String::as_str)
            .find(|name| !stays_inside(name))
    }
}

impl ArchivedCheckout {
    /// Returns the directory below which the pins of what the archive keeps
    /// lie. A record of version 2 names the pin of `HEAD` `<dir>/head`.
    #[must_use]
    pub fn pin_dir(&self) -> &str {
        self.pin.strip_suffix(HEAD_PIN).unwrap_or(&self.pin)
    }

    /// Returns every pin of the checkout, the pin of `HEAD` first, each
    /// with the object that it names.
    #[must_use]
    pub fn pins(&self) -> Vec<(String, String)> {
        let mut pins = vec![(self.pin.clone(), self.commit.clone())];
        pins.extend(self.kept.pins(self.pin_dir()));
        pins
    }

    /// Returns the repository that holds the checkout's pin: its mirror, or
    /// its source for a worktree.
    #[must_use]
    pub fn pin_repository(&self) -> &Path {
        self.pin_holder().path()
    }

    /// Returns the repository that holds the checkout's pin, and says
    /// whether it is a mirror.
    #[must_use]
    pub fn pin_holder(&self) -> RefHolder<'_> {
        self.mirror
            .as_deref()
            .map_or(RefHolder::Repository(&self.source), RefHolder::Mirror)
    }
}

/// A reference below a host's kept namespace, `refs/<host>/kept/`, such
/// as [`KEPT_NAMESPACE`](crate::KEPT_NAMESPACE), the only kind of
/// reference that a restore creates in a person's repository and so the
/// only kind that undoing one deletes. A record's text is untrusted, so a
/// name outside such a namespace, or one that climbs out of it, is refused
/// when the record is read, and [`Archives`](crate::Archives) refuses a record whose
/// references lie in another host's namespace.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub(crate) struct KeptRef(String);

impl KeptRef {
    /// Returns the reference below `host`'s kept namespace that keeps
    /// `commit`.
    pub(crate) fn of_commit(host: &Host, commit: &str) -> Result<Self, String> {
        Self::try_from(format!("{}{commit}", host.kept_namespace()))
    }

    /// Returns the reference's full name.
    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for KeptRef {
    type Error = String;

    fn try_from(name: String) -> Result<Self, String> {
        if below_a_host(&name, "kept") {
            Ok(Self(name))
        } else {
            Err(format!(
                "the reference {name} is not below refs/<host>/kept/",
                name = in_quotes(&name)
            ))
        }
    }
}

impl From<KeptRef> for String {
    fn from(reference: KeptRef) -> Self {
        reference.0
    }
}
