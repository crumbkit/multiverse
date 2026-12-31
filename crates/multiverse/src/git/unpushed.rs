//! Finds the commits and stashes that only a checkout holds.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use super::modules::git_dirs;
use super::origin_copies::copy_mirror_refs;
use super::{LOCAL_DEADLINE, detached, lines, run, run_ok, trimmed};
use crate::backend::SubmoduleWork;
use crate::error::Error;
use crate::host::Host;
use crate::overlap::each_inside;

/// Returns the pattern of the copies of the heads and tags of a clone's
/// mirror below `host`'s origin namespace, such as
/// `--glob=refs/mxv/origin/*`, as the mirror held them when the clone was
/// last counted, as [`copy_mirror_refs`] writes them. Earlier versions of mxv also kept copies of origin's tags
/// and notes there.
pub(super) fn origin_refs(host: &Host) -> String {
    format!("--glob={}*", host.origin_namespace())
}

pub(super) fn unpushed_commits(checkout: &Path, host: &Host) -> Result<Vec<String>, Error> {
    copy_mirror_refs(checkout, host)?;
    // Each git directory is a repository of its own, and its reads write
    // nothing.
    let unpushed = each_inside(&git_dirs(checkout)?, &|dir: &PathBuf| {
        unpushed_in(dir, host)
    })?;
    Ok(unpushed.into_iter().flatten().collect())
}

/// Returns the arguments of a git command that lists commits which make it list
/// those that any reference, `HEAD` or the `HEAD` of a linked worktree reaches,
/// and that no remote branch of `origin` does.
///
/// A reference that copies what a remote holds adds none: a remote branch,
/// git's copies of remote branches in `refs/prefetch`, `host`'s copies of the
/// mirror's heads and tags, and a pull request that was fetched under its own
/// name. A stash has its own report.
fn only_here(host: &Host) -> Vec<String> {
    let mirrored = host.origin_namespace();
    let copies = [
        "refs/remotes/",
        "refs/prefetch/",
        "refs/pull/",
        "refs/merge-requests/",
        &mirrored,
    ];
    let mut args: Vec<String> = copies
        .iter()
        .map(|copies| format!("--exclude={copies}*"))
        .collect();
    args.extend(["--exclude=refs/stash", "--all", "--not", "--remotes=origin"].map(str::to_owned));
    args.push(origin_refs(host));
    args.push("--".to_owned());
    args
}

/// Returns the commits that only the repository at `dir` holds: those of
/// [`only_here`], and those that only the reflog of a detached `HEAD` holds.
/// It writes nothing.
pub(super) fn unpushed_in(dir: &Path, host: &Host) -> Result<Vec<String>, Error> {
    // `HEAD` is named, so that git fails when it cannot read it.
    let mut args = ["rev-list", "HEAD"].map(str::to_owned).to_vec();
    args.extend(only_here(host));
    let held = lines(&run_ok(dir, &args, "rev-list", LOCAL_DEADLINE)?);
    let mut unpushed = detached::detached_commits(dir, host)?;
    unpushed.retain(|commit| !held.contains(commit));
    unpushed.extend(held);
    Ok(unpushed)
}

/// Returns a text for each commit of [`unpushed_in`] for the repository at
/// `dir`: the commit's short name, the first reference that reaches it, and
/// `of`, which says whose repository it is.
fn held_in(dir: &Path, of: &str, host: &Host) -> Result<Vec<String>, Error> {
    let mut args = ["log", "--no-show-signature", "--format=%H %S"]
        .map(str::to_owned)
        .to_vec();
    args.extend(only_here(host));
    let listed = lines(&run_ok(dir, &args, "log", LOCAL_DEADLINE)?);
    let holders: HashMap<&str, &str> = listed
        .iter()
        .filter_map(|line| line.split_once(' '))
        .collect();
    let unpushed = unpushed_in(dir, host)?;
    Ok(unpushed
        .iter()
        .map(|commit| {
            let holder = holders.get(commit.as_str());
            let holder = holder.copied().unwrap_or("the reflog of HEAD");
            let short = commit.get(..12).unwrap_or(commit);
            format!("{short} in {holder}{of}")
        })
        .collect())
}

/// Returns the texts of [`held_in`] for the clone at `clone`, when given, for
/// each submodule whose git directory it keeps, and for each of `apart`.
pub(super) fn held_commits(
    clone: Option<&Path>,
    apart: &[SubmoduleWork],
    host: &Host,
) -> Result<Vec<String>, Error> {
    let mut held = Vec::new();
    if let Some(clone) = clone {
        let modules = clone.join(".git").join("modules");
        for dir in git_dirs(clone)? {
            let of = match dir.strip_prefix(&modules) {
                Ok(name) => format!(" of the submodule {}", name.display()),
                Err(_) => String::new(),
            };
            held.extend(held_in(&dir, &of, host)?);
        }
    }
    for work in apart {
        let of = format!(" of the submodule {}", work.path);
        held.extend(held_in(&work.dir, &of, host)?);
    }
    Ok(held)
}

/// Returns the commit that `refs/stash` of the repository at `checkout` names,
/// or `None` when that reference does not exist.
pub(super) fn stash_tip(checkout: &Path) -> Result<Option<String>, Error> {
    const OPERATION: &str = "for-each-ref";
    let found = run(
        checkout,
        [OPERATION, "--format=%(objectname)", "refs/stash"],
        OPERATION,
        LOCAL_DEADLINE,
    )?;
    // git leaves out a reference that it cannot read, with a warning alone. A
    // trace that the caller asked for names the reference too.
    let unread = found.stderr.lines().any(|line| {
        let warns = ["warning: ", "error: "]
            .iter()
            .any(|word| line.starts_with(word));
        warns && line.contains("refs/stash")
    });
    if !found.status.success() || unread {
        return Err(found.failure(OPERATION, checkout));
    }
    Ok(Some(trimmed(&found.stdout)).filter(|commit| !commit.is_empty()))
}

pub(super) fn stashes(checkout: &Path) -> Result<Vec<String>, Error> {
    let Some(tip) = stash_tip(checkout)? else {
        return Ok(Vec::new());
    };
    let listed = run_ok(
        checkout,
        ["rev-list", "--walk-reflogs", "refs/stash", "--"],
        "rev-list",
        LOCAL_DEADLINE,
    )?;
    let mut stashes = lines(&listed);
    // The reflog can be gone, and the stash still names its newest entry.
    if !stashes.contains(&tip) {
        stashes.insert(0, tip);
    }
    Ok(stashes)
}
