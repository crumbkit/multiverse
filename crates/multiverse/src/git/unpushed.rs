//! Finds the commits and stashes that only a checkout holds.

use std::path::{Path, PathBuf};

use super::modules::git_dirs;
use super::origin_copies::copy_mirror_refs;
use super::{LOCAL_DEADLINE, detached, lines, run, run_ok, trimmed};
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
        // Only the clone itself comes from a workspace of a pull request.
        let pulls = dir == checkout;
        unpushed_in(dir, pulls, host)
    })?;
    Ok(unpushed.into_iter().flatten().collect())
}

/// Returns the commits that only the repository at `dir` holds: those that
/// `HEAD`, the `HEAD` of a linked worktree or any reference reaches, and that
/// no remote branch of `origin` does. It writes nothing.
///
/// A reference that copies what a remote holds adds none: a remote branch,
/// git's copies of remote branches in `refs/prefetch`, `host`'s own
/// references, and, with `pulls`, a pull request that was fetched under its
/// own name. A stash has its own report.
pub(super) fn unpushed_in(dir: &Path, pulls: bool, host: &Host) -> Result<Vec<String>, Error> {
    let own = format!("--exclude={}*", host.ref_namespace());
    let origin = origin_refs(host);
    let mut args = vec![
        // Named, so that git fails when it cannot read it.
        "HEAD",
        "--exclude=refs/remotes/*",
        "--exclude=refs/prefetch/*",
        "--exclude=refs/stash",
        &own,
    ];
    if pulls {
        args.extend(["--exclude=refs/pull/*", "--exclude=refs/merge-requests/*"]);
    }
    args.extend(["--all", "--not", "--remotes=origin", &origin, "--"]);
    let held = run_ok(
        dir,
        ["rev-list"].iter().chain(&args),
        "rev-list",
        LOCAL_DEADLINE,
    )?;
    let held = lines(&held);
    let mut unpushed = detached::detached_commits(dir, host)?;
    unpushed.retain(|commit| !held.contains(commit));
    unpushed.extend(held);
    Ok(unpushed)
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
    // git leaves out a reference that it cannot read, with a warning alone.
    if !found.status.success() || found.stderr.contains("refs/stash") {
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
