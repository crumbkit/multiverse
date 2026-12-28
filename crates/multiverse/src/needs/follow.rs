//! The walk of `mxv add --needed`: from the checkouts of a workspace, it
//! follows each required need to the repository that provides it, reads
//! that repository's own needs, and walks on until every required need
//! names a checkout the workspace has or will have.
//!
//! [`follow`] reads nothing itself. A [`Fetch`] reads the needs of a
//! provider that the workspace lacks, such as from the mirror of its
//! origin, so the walk is the same for a dry run and for a change, and a
//! test can give it providers that no network holds.
//!
//! The walk visits each origin key once, so a cycle of needs ends. Only a
//! need that names an SSH user other than `git` can be asked for again, as
//! [`follow`] says, which fetches again only from an address that the person
//! recorded. A need that a contract names, a need that a deployed provider
//! meets and a need that no variable requires in local mode are listed and
//! never fetched.

use std::collections::BTreeMap;
use std::path::Path;

use crate::manifest::deployed::Deployed;
use crate::mirror::RepoOrigin;
use crate::needs::{Need, NeedVariable, Provider};
use crate::phase_plan::{CheckoutMirror, origins};
use crate::record::Workspace;

mod clash;
#[cfg(test)]
mod tests;

pub use clash::{Clash, Holder};

/// Why mxv does not fetch the provider of a need that names an SSH user
/// other than `git`, when the provider's mirror records no address.
pub(crate) const ADDRESS_UNKNOWN: &str = "the need names an SSH user other than `git`, mxv has no address of yours for this repository, and it takes that user only from you";

/// One need of a consumer, with whether the consumer can start without it.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct WalkNeed {
    /// The need.
    pub need: Need,
    /// Whether a process requires it in local mode: true when a variable
    /// whose bind names the need is required, or when no variable binds it.
    pub required: bool,
}

/// Returns each need of `needs` with whether it is required. A need's
/// `[needs.*]` table names only its provider, and the starmap entries whose
/// bind names the need say whether each variable is required, so whether
/// the need is required is read from those entries and lives in one file.
/// A need is optional only when every provided variable of `bound` whose
/// bind names it is optional in local mode.
#[must_use]
pub fn walk_needs(needs: &[Need], bound: &[NeedVariable]) -> Vec<WalkNeed> {
    needs
        .iter()
        .map(|need| {
            let mut binds = bound.iter().filter(|variable| variable.need == need.name);
            let first = binds.next();
            let required =
                first.is_none_or(|first| first.required) || binds.any(|variable| variable.required);
            WalkNeed {
                need: need.clone(),
                required,
            }
        })
        .collect()
}

/// A checkout that the walk starts from: its folder in the workspace and
/// its needs.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Consumer {
    /// The checkout's folder.
    pub folder: String,
    /// Its needs, in name order.
    pub needs: Vec<WalkNeed>,
}

impl Consumer {
    /// Returns the consumer in `folder` with `needs`.
    #[must_use]
    pub const fn new(folder: String, needs: Vec<WalkNeed>) -> Self {
        Self { folder, needs }
    }
}

/// What a [`Fetch`] read of a provider that the workspace lacks.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Fetched {
    /// The provider's default branch has an `mxv.toml` with these needs.
    Needs(Vec<WalkNeed>),
    /// The provider's default branch has an `mxv.toml` that mxv refuses to
    /// parse.
    NeedsUnparsed {
        /// Each need of the file. Each counts as required, because a file
        /// that does not parse does not say which variables bind a need.
        needs: Vec<WalkNeed>,
        /// The parse error, as [`ManifestError`](crate::ManifestError)
        /// prints it.
        reason: String,
    },
    /// The provider's default branch has no `mxv.toml`.
    NoManifest,
    /// mxv could not fetch the provider, for this reason, which holds no
    /// password.
    Unreachable(String),
    /// mxv did not fetch the provider, because the need names an SSH user
    /// other than `git` and the provider's mirror records no address. It
    /// says nothing about the same repository in another need.
    AddressUnknown,
}

/// Reads the needs of a provider that the workspace has no checkout of.
pub trait Fetch {
    /// Fetches the origin `origin` and reads the needs of its default
    /// branch.
    fn fetch(&mut self, origin: &RepoOrigin) -> Fetched;
}

/// What the walk found for one need.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum NeededState {
    /// A checkout of the workspace provides it.
    Present,
    /// `mxv add --needed` added its provider.
    Added,
    /// `mxv add --needed` would add its provider.
    WouldAdd,
    /// `mxv add --needed` stopped before it added its provider, or the add of
    /// that provider failed.
    NotAdded,
    /// No variable requires it in local mode, so the walk does not follow
    /// it.
    Optional,
    /// A `[deployed.<folder>]` table of the workspace manifest meets it.
    Deployed,
    /// A contract names its provider, which the walk does not follow.
    Contract,
    /// mxv could not fetch its provider, or has no address to fetch it from.
    Unreachable,
}

impl NeededState {
    /// Returns the state as a row prints it, such as `would add`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Present => "present",
            Self::Added => "added",
            Self::WouldAdd => "would add",
            Self::NotAdded => "not added",
            Self::Optional => "optional",
            Self::Deployed => "deployed",
            Self::Contract => "contract",
            Self::Unreachable => "unreachable",
        }
    }
}

/// One need that the walk visited.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Needed {
    /// The folder of the checkout that declares the need, or that the
    /// provider gets when the walk adds it.
    pub consumer: String,
    /// The need.
    pub need: Need,
    /// What the walk found.
    pub state: NeededState,
    /// The folder of the checkout that provides it: the checkout the
    /// workspace has, the one that it adds or would add, or the folder of
    /// the `[deployed.*]` table. `None` for a contract, an optional need,
    /// an unreachable provider and one that is not added.
    pub folder: Option<String>,
    /// Why the provider is unreachable, or why the run stopped before it
    /// added the provider, or `None`.
    pub reason: Option<String>,
    /// Whether the provider is unreachable because only the person can give
    /// the address to fetch it from: [`Fetched::AddressUnknown`].
    pub address_unknown: bool,
}

/// What [`follow`] found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Walk {
    /// Each need visited, in the order of the walk: the workspace's
    /// checkouts in order, then each provider in the order it was found.
    pub rows: Vec<Needed>,
    /// Each provider to add, in the order found, with its folder.
    pub adds: Vec<(RepoOrigin, String)>,
    /// Each provider to add whose default branch has no `mxv.toml`, so the
    /// walk follows no needs from it.
    pub no_manifest: Vec<RepoOrigin>,
    /// Each provider to add whose `mxv.toml` does not parse, with the parse
    /// error, so the walk follows each of its needs as required.
    pub unparsed: Vec<(RepoOrigin, String)>,
}

/// The workspace as the walk sees it: which checkout provides an origin,
/// and which `[deployed.*]` table meets it.
#[expect(
    missing_debug_implementations,
    reason = "it holds a function, which has no Debug"
)]
pub struct Known<'a> {
    /// Returns the folder of the checkout of an origin, or `None`.
    pub checkout_of: &'a dyn Fn(&RepoOrigin) -> Option<String>,
    /// The `[deployed.*]` tables of the workspace manifest.
    pub deployed: &'a BTreeMap<String, Deployed>,
}

/// The state, the folder and the reason that the walk gave each provider it
/// visited, by origin key.
type Visited = BTreeMap<String, (NeededState, Option<String>, Option<String>)>;

/// Walks the required needs of `start` to the repositories that provide
/// them, and reads each provider that `known` lacks through `fetch`, at
/// most once for each origin key. A provider that `fetch` reads is walked
/// in turn. A provider whose fetch fails is unreachable, and the walk goes
/// on with the other needs. A need that names an SSH user other than `git`
/// is asked again after an answer that says that its address is unknown or
/// that the provider is unreachable. A need whose address is unknown gets the
/// answer of another need that names the same repository, when that one
/// reaches it.
pub fn follow(start: &[Consumer], known: &Known<'_>, fetch: &mut dyn Fetch) -> Walk {
    let mut walk = Walk::default();
    let mut queue: Vec<Consumer> = start.to_vec();
    // A second need for one provider repeats the first answer, so a cycle
    // ends.
    let mut visited = Visited::new();
    let mut next = 0;
    while let Some(consumer) = queue.get(next).cloned() {
        next += 1;
        for walk_need in &consumer.needs {
            let row = |state, folder: Option<String>, reason: Option<String>| Needed {
                consumer: consumer.folder.clone(),
                need: walk_need.need.clone(),
                state,
                folder,
                reason,
                address_unknown: false,
            };
            let origin = match &walk_need.need.provider {
                Provider::Repo(origin) => origin,
                Provider::Contract(_) => {
                    walk.rows.push(row(NeededState::Contract, None, None));
                    continue;
                }
            };
            if let Some(folder) = (known.checkout_of)(origin) {
                walk.rows
                    .push(row(NeededState::Present, Some(folder), None));
                continue;
            }
            if let Some(deployed) = known
                .deployed
                .values()
                .find(|deployed| deployed.matches(origin))
            {
                walk.rows.push(row(
                    NeededState::Deployed,
                    Some(deployed.folder.clone()),
                    None,
                ));
                continue;
            }
            if !walk_need.required {
                walk.rows.push(row(NeededState::Optional, None, None));
                continue;
            }
            let key = origin.key().to_string_lossy().into_owned();
            if let Some((state, folder, reason)) = visited.get(&key)
                && (*state != NeededState::Unreachable || !origin.names_another_user())
            {
                walk.rows.push(row(*state, folder.clone(), reason.clone()));
                continue;
            }
            let folder = origin.folder().unwrap_or_else(|| "repository".to_owned());
            let (state, folder, reason) = match fetch.fetch(origin) {
                Fetched::Unreachable(reason) => (NeededState::Unreachable, None, Some(reason)),
                Fetched::AddressUnknown => {
                    let reason = Some(ADDRESS_UNKNOWN.to_owned());
                    walk.rows.push(Needed {
                        address_unknown: true,
                        ..row(NeededState::Unreachable, None, reason)
                    });
                    continue;
                }
                Fetched::Needs(needs) => {
                    walk.adds.push((origin.clone(), folder.clone()));
                    queue.push(Consumer::new(folder.clone(), needs));
                    (NeededState::WouldAdd, Some(folder), None)
                }
                Fetched::NeedsUnparsed { needs, reason } => {
                    walk.adds.push((origin.clone(), folder.clone()));
                    walk.unparsed.push((origin.clone(), reason));
                    queue.push(Consumer::new(folder.clone(), needs));
                    (NeededState::WouldAdd, Some(folder), None)
                }
                Fetched::NoManifest => {
                    walk.adds.push((origin.clone(), folder.clone()));
                    walk.no_manifest.push(origin.clone());
                    (NeededState::WouldAdd, Some(folder), None)
                }
            };
            visited.insert(key, (state, folder.clone(), reason.clone()));
            walk.rows.push(row(state, folder, reason));
        }
    }
    walk.answer(&visited);
    walk
}

impl Walk {
    /// Gives each row whose address is unknown the answer in `visited` of
    /// another need that names the same repository. An unreachable one leaves
    /// the row its own reason and step.
    fn answer(&mut self, visited: &Visited) {
        for row in self.rows.iter_mut().filter(|row| row.address_unknown) {
            let Provider::Repo(origin) = &row.need.provider else {
                continue;
            };
            let key = origin.key().to_string_lossy();
            if let Some((state, folder, reason)) = visited.get(&*key)
                && *state != NeededState::Unreachable
            {
                row.state = *state;
                row.folder.clone_from(folder);
                row.reason.clone_from(reason);
                row.address_unknown = false;
            }
        }
    }

    /// Marks the provider in `folder` as added in each row that names it.
    pub fn added(&mut self, folder: &str) {
        for row in &mut self.rows {
            if row.state == NeededState::WouldAdd && row.folder.as_deref() == Some(folder) {
                row.state = NeededState::Added;
            }
        }
    }

    /// Marks each provider that is still to add as not added, after the add
    /// of the one in `failed` failed. The rows of the others give `reason`,
    /// and the rows of the failed one give none, because its failure says
    /// why.
    pub fn not_added(&mut self, failed: &str, reason: &str) {
        for row in &mut self.rows {
            if row.state == NeededState::WouldAdd {
                let folder = row.folder.take();
                row.state = NeededState::NotAdded;
                row.reason = (folder.as_deref() != Some(failed)).then(|| reason.to_owned());
            }
        }
    }
}

/// Returns the folder of the checkout of `workspace` that provides
/// `origin`, as the plan of `mxv up` matches a need to a checkout: the
/// clone whose mirror's key below `mirrors` is the origin's key, whatever
/// its folder, or a worktree whose folder is the origin's last name.
#[must_use]
pub fn checkout_of(
    workspace: &Workspace,
    mirrors: Option<&Path>,
    origin: &RepoOrigin,
) -> Option<String> {
    origins(workspace, mirrors)
        .into_iter()
        .find(|checkout| match &checkout.mirror {
            CheckoutMirror::Key(key) => key == origin.key(),
            CheckoutMirror::Worktree => {
                origin.folder().as_deref() == Some(checkout.folder.as_str())
            }
            CheckoutMirror::Elsewhere => false,
        })
        .map(|checkout| checkout.folder)
}
