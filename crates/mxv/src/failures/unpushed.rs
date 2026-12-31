//! The message and the repairs of a removal that commits stop which no remote
//! holds.

use std::fmt;
use std::path::{Path, PathBuf};

use multiverse::{Files, HeldBy, HeldCommit, HeldCommits, Unread, in_quotes};

use crate::command::{self, Word, git_in};
use crate::question::{first_listed, seen};

/// The word that makes git work in the git directory of a submodule whose folder
/// does not lead to it. Its config still names the folder, which git would enter.
pub(crate) const NO_FILES: &str = "--work-tree=.";

/// The most branches that a command of a repair names.
const MOST_BRANCHES: usize = 3;

/// The commits of a checkout that no remote holds, and what of the checkout mxv
/// cannot read.
#[derive(Debug, Default)]
pub(crate) struct Unpushed {
    /// Whether the checkout is a worktree, so only its submodules and the
    /// repositories inside it hold the commits.
    pub(crate) in_worktree: bool,
    /// The number of commits that deleting the checkout would lose.
    pub(crate) commits: u32,
    /// Those commits, by the repository that holds them.
    pub(crate) held: Vec<HeldCommits>,
    /// Each linked worktree made from the clone whose `HEAD` is one of them.
    pub(crate) worktrees: Vec<String>,
    /// Each part of the checkout that mxv cannot read, whose commits `commits`
    /// then leaves out.
    pub(crate) unread: Vec<Unread>,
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
    /// Returns the repositories that git does not track, or everything else.
    fn held_by(&self, untracked: bool) -> impl Iterator<Item = &HeldCommits> {
        let held = self.held.iter();
        held.filter(move |one| (one.by == HeldBy::Repository) == untracked)
    }

    /// Returns what the checkout and its submodules hold and origin does not, as
    /// what the checkout does, or `None` when they hold nothing of their own. A
    /// clone counts against its remote branches and against what its mirror last
    /// fetched from origin, so the text says when that was.
    fn own_text(&self) -> Option<String> {
        let apart = self.held_by(true).map(HeldCommits::count);
        let commits = self.commits.saturating_sub(apart.sum());
        if commits == 0 {
            return None;
        }
        let when = match &self.fetched_ago {
            None if self.in_worktree => " in its submodules".to_owned(),
            Some(age) => format!(" when its mirror last fetched origin {age} ago"),
            None => " and its mirror has never fetched origin".to_owned(),
        };
        let mut text = format!("holds {} that origin did not hold{when}", counted(commits));
        let held = texts(self.held_by(false));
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

    /// Returns what the repositories that git does not track hold and no remote
    /// of them does, or `None` when they hold nothing of their own.
    fn untracked_text(&self) -> Option<String> {
        let commits: u32 = self.held_by(true).map(HeldCommits::count).sum();
        let place = match self.held_by(true).count() {
            0 => return None,
            1 => "in a repository",
            _ => "in repositories",
        };
        Some(format!(
            "holds {} that no remote holds, {place} that git does not track: {}",
            counted(commits),
            first_listed(&texts(self.held_by(true)))
        ))
    }
}

/// Writes the text of [`MxvFailure::Unpushed`](super::MxvFailure::Unpushed):
/// the commits of the checkout and its submodules, those of the repositories
/// inside it that git does not track, and what mxv cannot read, each when there
/// is one.
pub(super) fn text(
    formatter: &mut fmt::Formatter<'_>,
    name: &str,
    path: &Path,
    work: &Unpushed,
) -> fmt::Result {
    let kind = if work.in_worktree {
        "checkout"
    } else {
        "clone"
    };
    write!(
        formatter,
        "the {kind} {} of the workspace {name}",
        seen(path)
    )?;
    let unread = work.unread.iter().map(|unread| {
        let what = if unread.hides_changes() {
            "changes"
        } else {
            "commits"
        };
        format!("has {unread}, so mxv cannot tell which {what} it holds")
    });
    let clauses = work.own_text().into_iter().chain(work.untracked_text());
    for (at, clause) in clauses.chain(unread).enumerate() {
        let before = if at == 0 { " " } else { "; it also " };
        write!(formatter, "{before}{clause}")?;
    }
    Ok(())
}

/// Returns the repairs of a removal that `work` of the checkout at `path` stops,
/// each a step of its own, and each only when it applies. With one repository to
/// repair, a step names its folder and the commit or the branch. No step runs git
/// in a submodule whose changes mxv does not read, or in a repository inside one:
/// the repair of the submodule moves both.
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
    let covered = |at: &str| work.unread.iter().any(|unread| unread.covers(at));
    let read = work
        .held
        .iter()
        .filter(|held| held.by != HeldBy::Repository || !covered(&held.path));
    let (reached, stranded): (Vec<&HeldCommits>, Vec<&HeldCommits>) =
        read.partition(|held| held.remote.is_some());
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
    let unread = work
        .unread
        .iter()
        .filter(|one| !matches!(one, Unread::Repository(at) if covered(at)));
    let mut unread: Vec<String> = unread.map(|one| readable(path, one)).collect();
    unread.dedup();
    repairs.extend(unread);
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

/// Returns the repair that pushes the branches of `inner`, the submodules and the
/// repositories inside the checkout, or `None` without any.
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

/// Returns the repair of `unread`, a part of the checkout at `path`.
pub(crate) fn readable(path: &Path, unread: &Unread) -> String {
    let move_out = |at: &str| {
        let folder = seen(&path.join(at));
        format!("move the submodule {folder} out of the workspace")
    };
    match unread {
        Unread::Submodule => "repair or move out the submodule that git cannot read".to_owned(),
        Unread::SubmoduleName(_) | Unread::SubmoduleDepth(_) => {
            "move the submodule that mxv cannot read out of the workspace".to_owned()
        }
        Unread::SubmoduleOwnGitDir {
            path: at,
            around: Some(around),
        } => own_git_dir(path, around, at).unwrap_or_else(|| move_out(at)),
        Unread::SubmoduleReplaced { path: at, kept } => format!(
            "run no git command in the folder {}, because it holds another repository, whose config and hooks git would use; compare its files with what the git directory that the checkout keeps for the submodule holds, {}, and move the folder out of the workspace",
            seen(&path.join(at)),
            seen(kept)
        ),
        Unread::SubmoduleOwnGitDir { path: at, .. } | Unread::SubmoduleElsewhere(at) => {
            move_out(at)
        }
        Unread::Repository(at) => format!(
            "repair the repository {} that git cannot read, or move it out of the workspace",
            seen(&path.join(at))
        ),
        Unread::Folder(at) => format!(
            "make the folder {} readable, or move it out of the workspace",
            seen(&path.join(at))
        ),
        Unread::FolderDepth(_) => {
            "move the deep folder that this error names out of the workspace".to_owned()
        }
    }
}

/// Returns the repair of the submodule at `at` of the checkout at `path`, whose
/// git directory lies in its own folder. git moves it to those that the checkout
/// at `around`, a path below `path`, keeps, with its config and hooks and those of
/// the submodules inside it. The person reads them first, because the command makes
/// each one part of the checkout. Returns `None` when no command line prints the
/// paths.
fn own_git_dir(path: &Path, around: &str, at: &str) -> Option<String> {
    // The components leave out the `/` at the end.
    let dir: PathBuf = path.join(around).components().collect();
    let words: [&dyn Word; 8] = [
        &"-C",
        &dir,
        &"-c",
        &"core.fsmonitor=false",
        &"submodule",
        &"absorbgitdirs",
        &"--",
        &at.strip_prefix(around).unwrap_or(at),
    ];
    let absorb = command::line("git", &words)?;
    Some(format!(
        "open {} in an editor, read each hook in {}, and do both for each submodule inside it, because the command makes that config and those hooks part of the checkout, and git runs the hooks and the programs that the config names. When you know each of them, run `{absorb}`, which moves the git directory to where the checkout keeps the others. Or move the submodule out of the workspace",
        seen(&path.join(at).join(".git/config")),
        seen(&path.join(at).join(".git/hooks"))
    ))
}
