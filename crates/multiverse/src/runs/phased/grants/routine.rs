//! The rule that says which access of a sandboxed host unit is routine, so that
//! mxv grants it without a person's yes.
//!
//! Routine is what stays inside the workspace: to run in the sandbox, `$STATE`,
//! the `listen` ports, which the manifest allows only when they are the unit's
//! own, the `connect` targets, which the manifest allows only when they are units
//! or services of the workspace, and a write to a build folder. Everything else
//! asks: a unit outside the sandbox, a secret and any other write. A check that
//! fails and a permission that this module does not know ask too.
//!
//! A write is to a build folder when a folder on its path has one of the names of
//! [`BUILD_FOLDERS`], no part of it is a `.git`, and git, asked in the unit's own
//! checkout, ignores both that folder and the full path and tracks no file at or
//! below them. Neither the name nor git is enough alone: git also
//! ignores `.env`, and some repositories track scripts in `build`.
//!
//! Before it asks git, the module looks at each part of the path that exists. A
//! part that is a symbolic link leads elsewhere. A part that the disk stores in
//! other letters, as `Build` for `build` on a file system that ignores case, can
//! hold tracked files that git does not find under the asked name. A folder with
//! a `.git` of its own is another repository, whose tracked files the checkout's
//! git does not know. Each of the three asks.
//!
//! `git check-ignore` compares the index in exact letters, so it calls `build`
//! ignored although git tracks `Build/run.sh`, which a file system that ignores
//! case puts in the same folder. The disk does not always show it: `build` can be
//! older than the tracked file, and the tracked folder can be absent, as in a
//! sparse checkout. So the module also asks the index for the path in any letter
//! case, whether or not the path is on the disk and on every file system. git
//! folds only the ASCII letters. Two names that differ in the case of another
//! letter, such as `é`, count as two folders here.

use std::collections::BTreeMap;
use std::io;
use std::path::{Component, Path, PathBuf};

use phase::{Grant, GrantPlace, Permissions};

use super::PermissionAsk;
use crate::git::{ignores_folders, tracks_in_any_case};

#[cfg(test)]
mod tests;

/// The names of the folders that a tool makes again, compared exactly. A person
/// approved this list for access without a yes, so it is not the list of what a
/// removal deletes ([`DISPOSABLE`](crate::DISPOSABLE)), and a name that joins the
/// other list does not join this one.
const BUILD_FOLDERS: &[&str] = &["target", "node_modules", "dist", "build", ".cache"];

/// Why a write path is not routine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum WriteReason {
    /// A part of the path is a `.git`.
    GitFolder,
    /// No folder on the path has the name of a build folder.
    NotBuildFolder,
    /// git does not ignore the build folder or the path, or it tracks a file in
    /// the build folder beside the path.
    NotIgnored,
    /// The path is a folder in which git tracks a file, in any letter case, or a
    /// submodule that is not initialised.
    HoldsTracked,
    /// The path is a link or lies behind one, lies in another repository, or git
    /// gave no answer.
    Unchecked,
}

impl WriteReason {
    /// Returns the words that follow the path in a question.
    #[must_use]
    pub const fn words(self) -> &'static str {
        match self {
            Self::GitFolder => "in a .git folder, whose hooks git runs",
            Self::NotBuildFolder => "which is not a build folder",
            Self::NotIgnored => "which the repository does not ignore",
            Self::HoldsTracked => "which holds a file that git tracks",
            Self::Unchecked => "which git could not check",
        }
    }
}

/// A path that a unit asks to write and that is not routine.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct AskedWrite {
    /// The path, relative to the unit's checkout.
    pub path: String,
    /// Why it needs a yes.
    pub reason: WriteReason,
}

/// The routine access of the units of one set of repositories, which needs no
/// yes and which no grant file holds.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Routine {
    /// What each unit may do, by its name and the file that a grant entry of it
    /// would name.
    units: BTreeMap<(String, Option<GrantPlace>), Permissions>,
}

impl Routine {
    /// Adds `allowed` to the routine access of the unit `unit` that `from`
    /// declares.
    pub(super) fn add(&mut self, unit: &str, from: Option<GrantPlace>, allowed: Permissions) {
        let held = self.units.entry((unit.to_owned(), from)).or_default();
        held.write.extend(allowed.write);
        held.listen.extend(allowed.listen);
        held.connect.extend(allowed.connect);
    }

    /// Adds `other`, the routine access of another workspace of the same
    /// repositories.
    pub fn merge(&mut self, other: Self) {
        for ((unit, from), allowed) in other.units {
            self.add(&unit, from, allowed);
        }
    }

    /// Returns this access without each write that `ask` names. Two workspaces
    /// can differ in what git ignores, and a path that one of them asks about is
    /// then in the question alone.
    #[must_use]
    pub fn without(mut self, ask: &PermissionAsk) -> Self {
        for asked in ask.units() {
            let key = (asked.unit, asked.from);
            let Some(allowed) = self.units.get_mut(&key) else {
                continue;
            };
            let before = allowed.write.len();
            for write in &asked.writes {
                allowed.write.remove(&write.path);
            }
            if allowed.write.len() < before && *allowed == Permissions::default() {
                self.units.remove(&key);
            }
        }
        self
    }

    /// Returns each unit with the plain words of each thing it may do, in name
    /// order.
    pub fn units(&self) -> impl Iterator<Item = (&str, Vec<String>)> {
        let units = self.units.iter();
        units.map(|((unit, _), allowed)| (unit.as_str(), allowed.words()))
    }

    /// Returns the number of permissions, which is that of the words of
    /// [`Routine::units`].
    #[must_use]
    pub fn count(&self) -> usize {
        self.units().map(|(_, words)| words.len()).sum()
    }
}

/// What [`Judge::judge`] makes of one unit's request.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Judged {
    /// What needs a person's yes, or `None` when nothing does.
    pub(super) asks: Option<Grant>,
    /// The routine access, or `None` when the request holds none.
    pub(super) routine: Option<Permissions>,
    /// Why each write path of `asks` needs a yes.
    pub(super) reasons: BTreeMap<String, WriteReason>,
}

/// Applies the rule to the units of one command. It keeps git's answers, because
/// many units of a checkout write the same folder.
#[derive(Debug)]
pub(super) struct Judge {
    /// The caller's `PATH` and `HOME`, which git gets.
    environment: BTreeMap<String, String>,
    /// Why each path asks, or `None` for a routine one, by checkout and path.
    known: BTreeMap<(PathBuf, String), Option<WriteReason>>,
}

impl Judge {
    /// Returns the judge whose git gets `environment` from the caller.
    pub(super) const fn new(environment: BTreeMap<String, String>) -> Self {
        Self {
            environment,
            known: BTreeMap::new(),
        }
    }

    /// Splits `request`, what a unit that runs in `checkout` asks the sandbox
    /// for, into what needs a yes and what is routine. Every write asks when the
    /// checkout is unknown.
    pub(super) fn judge(&mut self, request: Grant, checkout: Option<&Path>) -> Judged {
        let requested = match request {
            Grant::Sandboxed(requested) => requested,
            outside @ (Grant::Unsandboxed | _) => {
                return Judged {
                    asks: Some(outside),
                    ..Judged::default()
                };
            }
        };
        // The routine parts move out of the request, so a permission that a
        // later phase adds stays in it and asks.
        let mut asks = requested.clone();
        let mut routine = Permissions::default();
        std::mem::swap(&mut routine.listen, &mut asks.listen);
        std::mem::swap(&mut routine.connect, &mut asks.connect);
        let mut reasons = BTreeMap::new();
        for path in std::mem::take(&mut asks.write) {
            match self.reason(checkout, &path) {
                None => {
                    routine.write.insert(path);
                }
                Some(reason) => {
                    reasons.insert(path.clone(), reason);
                    asks.write.insert(path);
                }
            }
        }
        // A unit that asks for nothing at all still runs in the sandbox.
        let bare = requested == Permissions::default();
        Judged {
            asks: (asks != Permissions::default()).then_some(Grant::Sandboxed(asks)),
            routine: (bare || routine != Permissions::default()).then_some(routine),
            reasons,
        }
    }

    /// Returns why the write path `path` in `checkout` needs a yes, or `None`
    /// when it is routine.
    fn reason(&mut self, checkout: Option<&Path>, path: &str) -> Option<WriteReason> {
        let build = match BuildPath::of(path) {
            Ok(build) => build,
            Err(reason) => return Some(reason),
        };
        let Some(checkout) = checkout else {
            return Some(WriteReason::Unchecked);
        };
        let key = (checkout.to_path_buf(), path.to_owned());
        if let Some(known) = self.known.get(&key) {
            return *known;
        }
        let reason = build.reason_in(checkout, &self.environment);
        self.known.insert(key, reason);
        reason
    }
}

/// A write path with a build folder on it.
struct BuildPath<'a> {
    /// The parts of the path.
    parts: Vec<&'a str>,
    /// The number of parts up to and with each build folder, at least one.
    folders: Vec<usize>,
}

impl<'a> BuildPath<'a> {
    /// Reads `path`, or returns why its names alone make it ask.
    fn of(path: &'a str) -> Result<Self, WriteReason> {
        let mut parts = Vec::new();
        for component in Path::new(path).components() {
            match component {
                Component::CurDir => {}
                Component::Normal(name) => {
                    parts.push(name.to_str().ok_or(WriteReason::NotBuildFolder)?);
                }
                // The manifest refuses these, so none arrives here.
                Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                    return Err(WriteReason::NotBuildFolder);
                }
            }
        }
        if parts.iter().any(|part| is_git(part)) {
            return Err(WriteReason::GitFolder);
        }
        let folders: Vec<usize> = (1..)
            .zip(&parts)
            .filter(|(_, part)| BUILD_FOLDERS.contains(part))
            .map(|(count, _)| count)
            .collect();
        if folders.is_empty() {
            return Err(WriteReason::NotBuildFolder);
        }
        Ok(Self { parts, folders })
    }

    /// Returns why the path needs a yes in `checkout`, or `None` when it is
    /// routine there.
    fn reason_in(
        &self,
        checkout: &Path,
        environment: &BTreeMap<String, String>,
    ) -> Option<WriteReason> {
        let reason = self.rule_in(checkout, environment)?;
        // git calls a folder with a tracked file not ignored, whatever its rules
        // say. This only chooses the words: the write asks either way. The `/`
        // at the end finds files below the path and a submodule at it, and not a
        // file at it.
        let below = [format!("{}/", self.parts.join("/"))];
        if reason == WriteReason::NotIgnored
            && matches!(tracks_in_any_case(checkout, environment, &below), Ok(true))
        {
            return Some(WriteReason::HoldsTracked);
        }
        Some(reason)
    }

    /// Applies the rule to the path in `checkout`, as [`Self::reason_in`] does,
    /// with [`WriteReason::NotIgnored`] also for a tracked file.
    fn rule_in(
        &self,
        checkout: &Path,
        environment: &BTreeMap<String, String>,
    ) -> Option<WriteReason> {
        if !self.in_place(checkout) {
            return Some(WriteReason::Unchecked);
        }
        let start = |count: usize| {
            let parts: Vec<&str> = self.parts.iter().copied().take(count).collect();
            parts.join("/")
        };
        let mut asked = vec![self.parts.join("/")];
        asked.extend(self.folders.iter().map(|count| start(*count)));
        let Ok(ignored) = ignores_folders(checkout, environment, &asked) else {
            return Some(WriteReason::Unchecked);
        };
        let Some((true, folders)) = ignored.split_first() else {
            return Some(WriteReason::NotIgnored);
        };
        // The deepest ignored build folder holds the fewest files, so it is the
        // one that can make the write routine.
        let mut build = self.folders.iter().zip(folders);
        let Some((count, _)) = build.rfind(|(_, ignored)| **ignored) else {
            return Some(WriteReason::NotIgnored);
        };
        let asked = [start(*count), self.parts.join("/")];
        match tracks_in_any_case(checkout, environment, &asked) {
            Ok(false) => None,
            Ok(true) => Some(WriteReason::NotIgnored),
            Err(_) => Some(WriteReason::Unchecked),
        }
    }

    /// Reports whether each part of the path that exists below `checkout` is
    /// what its name says: no link, stored in the same letters, in no other
    /// repository, and a folder up to the first build folder.
    fn in_place(&self, checkout: &Path) -> bool {
        let Ok(mut path) = checkout.canonicalize() else {
            return false;
        };
        let first = self.folders.first().copied().unwrap_or_default();
        for (count, part) in (1..).zip(&self.parts) {
            path.push(part);
            let found = match path.symlink_metadata() {
                Ok(found) => found,
                // Nothing exists below a part that does not.
                Err(error) => return error.kind() == io::ErrorKind::NotFound,
            };
            if count <= first && !found.is_dir() {
                return false;
            }
            if path.canonicalize().ok().as_ref() != Some(&path) {
                return false;
            }
            match path.join(".git").symlink_metadata() {
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                    ) => {}
                Ok(_) | Err(_) => return false,
            }
        }
        true
    }
}

/// Reports whether `part` names a `.git` on any file system: in any letter case,
/// and with the characters between its letters that HFS+ leaves out of a name.
fn is_git(part: &str) -> bool {
    let unseen = |character: &char| {
        matches!(
            *character,
            '\u{200c}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{206a}'..='\u{206f}' | '\u{feff}'
        )
    };
    let seen: String = part
        .chars()
        .filter(|character| !unseen(character))
        .collect();
    seen.eq_ignore_ascii_case(".git")
}
