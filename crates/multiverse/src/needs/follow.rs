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
//! The walk visits each origin key once, so a cycle of needs ends. A
//! need that a contract names, a need that a deployed provider meets and a
//! need that no variable requires in local mode are listed and never
//! fetched.

use std::collections::BTreeMap;
use std::path::Path;

use crate::manifest::deployed::Deployed;
use crate::mirror::RepoOrigin;
use crate::needs::{Need, NeedVariable, Provider};
use crate::phase_plan::{CheckoutMirror, origins};
use crate::record::Workspace;

#[cfg(test)]
mod tests;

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
    /// The provider's default branch has no `mxv.toml`.
    NoManifest,
    /// mxv could not fetch the provider, for this reason, which holds no
    /// password.
    Unreachable(String),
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
    /// No variable requires it in local mode, so the walk does not follow
    /// it.
    Optional,
    /// A `[deployed.<folder>]` table of the workspace manifest meets it.
    Deployed,
    /// A contract names its provider, which the walk does not follow.
    Contract,
    /// mxv could not fetch its provider.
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
    /// the `[deployed.*]` table. `None` for a contract, an optional need
    /// and an unreachable provider.
    pub folder: Option<String>,
    /// Why the provider is unreachable, or `None`.
    pub reason: Option<String>,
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

/// Walks the required needs of `start` to the repositories that provide
/// them, and reads each provider that `known` lacks through `fetch`, at
/// most once for each origin key. A provider that `fetch` reads is walked
/// in turn. A provider whose fetch fails is unreachable, and the walk goes
/// on with the other needs.
pub fn follow(start: &[Consumer], known: &Known<'_>, fetch: &mut dyn Fetch) -> Walk {
    let mut walk = Walk::default();
    let mut queue: Vec<Consumer> = start.to_vec();
    // The state and folder that the walk gave each provider it visited, by
    // origin key, so a second need for one provider repeats the first
    // answer and a cycle ends.
    let mut visited: BTreeMap<String, (NeededState, Option<String>, Option<String>)> =
        BTreeMap::new();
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
            if let Some((state, folder, reason)) = visited.get(&key) {
                walk.rows.push(row(*state, folder.clone(), reason.clone()));
                continue;
            }
            let folder = origin.folder().unwrap_or_else(|| "repository".to_owned());
            let (state, folder, reason) = match fetch.fetch(origin) {
                Fetched::Unreachable(reason) => (NeededState::Unreachable, None, Some(reason)),
                Fetched::Needs(needs) => {
                    walk.adds.push((origin.clone(), folder.clone()));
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
    walk
}

/// What already has the folder that a provider of the walk would take.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Holder {
    /// A provider that the walk found earlier, with this origin.
    Provider(RepoOrigin),
    /// A checkout that the workspace has.
    Checkout,
}

/// A provider of the walk whose folder something else already has, so
/// `mxv add` of it would fail.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Clash {
    /// The folder.
    pub folder: String,
    /// The origin of the provider that would take it.
    pub origin: RepoOrigin,
    /// What already has it.
    pub holder: Holder,
}

impl Walk {
    /// Returns the first provider to add whose folder, compared without
    /// case, is one of `folders`, the checkout folders of the workspace,
    /// or the folder of a provider found before it. Two repositories with
    /// one last name, such as `github.com/acme/auth` and
    /// `github.com/other/auth`, both get the folder `auth`, and the second
    /// `mxv add` would fail, so `mxv add --needed` checks this before it
    /// adds anything.
    #[must_use]
    pub fn clash<'a>(&self, folders: impl IntoIterator<Item = &'a str> + Clone) -> Option<Clash> {
        self.adds
            .iter()
            .enumerate()
            .find_map(|(index, (origin, folder))| {
                let holder = if folders
                    .clone()
                    .into_iter()
                    .any(|taken| taken.eq_ignore_ascii_case(folder))
                {
                    Holder::Checkout
                } else {
                    let (earlier, _) = self
                        .adds
                        .iter()
                        .take(index)
                        .find(|(_, taken)| taken.eq_ignore_ascii_case(folder))?;
                    Holder::Provider(earlier.clone())
                };
                Some(Clash {
                    folder: folder.clone(),
                    origin: origin.clone(),
                    holder,
                })
            })
    }

    /// Marks the provider in `folder` as added in each row that names it.
    pub fn added(&mut self, folder: &str) {
        for row in &mut self.rows {
            if row.state == NeededState::WouldAdd && row.folder.as_deref() == Some(folder) {
                row.state = NeededState::Added;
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
