//! The message and the repairs of a removal that commits stop which no remote
//! holds.

use std::fmt;
use std::path::Path;

use multiverse::{Files, HeldBy, HeldCommit, HeldCommits, in_quotes};

use crate::command::{Word, git_in};
use crate::question::{first_listed, seen};

/// The word that makes git work in the git directory of a submodule whose folder
/// does not lead to it. Its config still names the folder, which git would enter.
const NO_FILES: &str = "--work-tree=.";

/// The most branches that a command of a repair names.
const MOST_BRANCHES: usize = 3;

/// The commits of a checkout that no remote holds.
#[derive(Debug, Default)]
pub(crate) struct Unpushed {
    /// The number of commits that deleting the checkout would lose.
    pub(crate) commits: u32,
    /// Those commits, by the repository that holds them.
    pub(crate) held: Vec<HeldCommits>,
    /// Each linked worktree made from the clone whose `HEAD` is one of them.
    pub(crate) worktrees: Vec<String>,
    /// How long ago the clone's mirror last fetched from origin. The
    /// count compares against the heads and tags that the mirror held
    /// then, and against the clone's own remote branches. `None` when
    /// the mirror has never fetched.
    pub(crate) fetched_ago: Option<crumbkit::Age>,
}

/// Returns `count` commits as words, such as `1 commit`.
fn counted(count: u32) -> String {
    format!("{count} {}", if count == 1 { "commit" } else { "commits" })
}

/// Returns the texts of the commits of `held`.
fn texts<'a>(held: impl Iterator<Item = &'a HeldCommits>) -> Vec<String> {
    held.flat_map(HeldCommits::texts).collect()
}

impl Unpushed {
    /// Returns what the checkout and its submodules hold and origin does not.
    fn own_text(&self) -> Option<String> {
        if self.commits == 0 {
            return None;
        }
        let when = match &self.fetched_ago {
            Some(age) => format!(" when its mirror last fetched origin {age} ago"),
            None => " and its mirror has never fetched origin".to_owned(),
        };
        let mut text = format!(
            "holds {} that origin did not hold{when}",
            counted(self.commits)
        );
        let held = texts(self.held.iter());
        if !held.is_empty() {
            text.push_str("; origin lacks ");
            text.push_str(&first_listed(&held));
        }
        if !self.worktrees.is_empty() {
            text.push_str(
                "; such a commit is checked out in a linked worktree made from the clone: ",
            );
            text.push_str(&first_listed(&self.worktrees));
        }
        Some(text)
    }
}

/// Writes the text of [`MxvFailure::Unpushed`](super::MxvFailure::Unpushed).
pub(super) fn text(
    formatter: &mut fmt::Formatter<'_>,
    name: &str,
    path: &Path,
    work: &Unpushed,
) -> fmt::Result {
    write!(
        formatter,
        "the clone {} of the workspace {name}",
        seen(path)
    )?;
    if let Some(clause) = work.own_text() {
        write!(formatter, " {clause}")?;
    }
    Ok(())
}

/// Returns the repairs of a removal that `work` of the checkout at `path` stops,
/// each a step of its own, and each only when it applies.
pub(super) fn repairs(path: &Path, work: &Unpushed) -> Vec<String> {
    let mut repairs = Vec::new();
    let has_branch = |held: &HeldCommits| held.commits.iter().any(|one| one.branch().is_some());
    let own = |held: &HeldCommits| held.by == HeldBy::Checkout;
    let unnamed = work.commits > 0 && work.held.is_empty();
    if unnamed || work.held.iter().any(|held| own(held) && has_branch(held)) {
        let push = git_in(path, &[&"push", &"origin", &"HEAD"], "", "push origin HEAD");
        repairs.push(format!(
            "push each branch of the checkout that holds such a commit, the one that is checked out with {push}"
        ));
    }
    let (reached, stranded): (Vec<&HeldCommits>, Vec<&HeldCommits>) =
        work.held.iter().partition(|held| held.remote.is_some());
    repairs.extend(branch_first(&reached));
    let inner: Vec<&HeldCommits> = reached
        .into_iter()
        .filter(|held| !own(held) && has_branch(held))
        .collect();
    repairs.extend(push_inner(&inner));
    match &stranded[..] {
        [] => {}
        [one] => repairs.push(format!(
            "move {} out of the workspace, because no remote outside the workspace holds its commits",
            seen(&one.dir)
        )),
        _ => repairs.push(
            "move out of the workspace each repository that this error names and that has no remote outside the workspace"
                .to_owned(),
        ),
    }
    repairs
}

/// Returns the start of a git command for the folder of each of `held`.
fn anywhere<'a>(mut held: impl Iterator<Item = &'a HeldCommits>) -> &'static str {
    if held.any(|one| one.files != Files::Present) {
        "git -C <FOLDER> --work-tree=."
    } else {
        "git -C <FOLDER>"
    }
}

/// Returns the words that say where `<FOLDER>` of [`anywhere`] is for each
/// submodule of `held` whose folder holds another repository, or nothing without
/// one.
fn never_there<'a>(held: impl Iterator<Item = &'a HeldCommits>) -> String {
    let mut dirs: Vec<String> = held
        .filter(|one| one.files == Files::Replaced)
        .map(|one| one.dir.display().to_string())
        .collect();
    dirs.dedup();
    if dirs.is_empty() {
        return String::new();
    }
    format!(
        "; for a submodule whose folder holds another repository, <FOLDER> is never that folder but the git directory that the checkout keeps: {}",
        first_listed(&dirs)
    )
}

/// Returns the repair that gives each commit of `held` that no branch holds one,
/// or `None` when a branch holds each.
fn branch_first(held: &[&HeldCommits]) -> Option<String> {
    let loose: Vec<(&HeldCommits, &HeldCommit)> = held
        .iter()
        .flat_map(|held| held.commits.iter().map(move |one| (*held, one)))
        .filter(|(_, one)| one.branch().is_none())
        .collect();
    let (first, commit) = loose.first()?;
    let one_folder = loose.iter().all(|(held, _)| held.dir == first.dir);
    let mut words: Vec<&dyn Word> = Vec::new();
    if first.files != Files::Present {
        words.push(&NO_FILES);
    }
    words.push(&"branch");
    let branch = if !one_folder {
        let start = anywhere(loose.iter().map(|(held, _)| *held));
        let never = never_there(loose.iter().map(|(held, _)| *held));
        format!("`{start} branch <NAME> <COMMIT>`{never}")
    } else if loose.len() == 1 {
        let last = format!("<NAME> {}", commit.short());
        git_in(&first.dir, &words, &last, "branch")
    } else {
        git_in(&first.dir, &words, "<NAME> <COMMIT>", "branch")
    };
    let marked = loose.iter().any(|(_, one)| {
        let holder = one.holder.as_deref().unwrap_or_default();
        holder.starts_with("refs/tags/") || holder.starts_with("refs/notes/")
    });
    let why = if marked {
        ", because a pushed tag or note does not count"
    } else {
        ""
    };
    Some(format!(
        "keep each commit that no branch holds on a branch with {branch}, and push that branch{why}"
    ))
}

/// Returns the repair that pushes the branches of `inner`, the submodules
/// inside the checkout, or `None` without any.
fn push_inner(inner: &[&HeldCommits]) -> Option<String> {
    let [one] = inner else {
        return (!inner.is_empty()).then(|| {
            let start = anywhere(inner.iter().copied());
            format!(
                "push each branch that holds such a commit from the folder of its repository, with `{start} push <REMOTE> <BRANCH>`{}",
                never_there(inner.iter().copied())
            )
        });
    };
    let mut branches: Vec<&str> = one.commits.iter().filter_map(HeldCommit::branch).collect();
    branches.sort_unstable();
    branches.dedup();
    let remote = one.remote.as_deref().unwrap_or("origin");
    // Git reads a word that starts with `-` as an option, and pushes one that
    // starts with `+` by force.
    let plain = |word: &str| !word.starts_with(['-', '+']);
    let mut words: Vec<&dyn Word> = Vec::new();
    if one.files != Files::Present {
        words.push(&NO_FILES);
    }
    words.push(&"push");
    let placeholder = if !plain(remote) {
        "<REMOTE> <BRANCH>"
    } else if branches.len() > MOST_BRANCHES || !branches.iter().all(|branch| plain(branch)) {
        words.push(&remote);
        "<BRANCH>"
    } else {
        words.push(&remote);
        words.extend(branches.iter().map(|branch| branch as &dyn Word));
        ""
    };
    let push = git_in(&one.dir, &words, placeholder, "push");
    Some(format!(
        "push the commits of {} with {push}",
        in_quotes(&one.path)
    ))
}
