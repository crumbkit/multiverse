//! Finds the commits and stashes that only a checkout holds.

use std::path::{Path, PathBuf};

use super::modules::git_dirs;
use super::origin_copies::copy_mirror_refs;
use super::{LOCAL_DEADLINE, detached, lines, run, run_ok};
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
    let origin = origin_refs(host);
    // Each git directory is a repository of its own, and its reads write
    // nothing.
    let unpushed = each_inside(&git_dirs(checkout)?, &|dir: &PathBuf| {
        unpushed_in(dir, &origin, host)
    })?;
    Ok(unpushed.into_iter().flatten().collect())
}

/// Returns the commits that only the repository at `dir` holds. `origin` is
/// the pattern of [`origin_refs`].
fn unpushed_in(dir: &Path, origin: &str, host: &Host) -> Result<Vec<String>, Error> {
    let held = run_ok(
        dir,
        [
            "rev-list",
            "HEAD",
            "--branches",
            "--tags",
            "--glob=refs/notes/*",
            "--not",
            "--remotes=origin",
            origin,
            "--",
        ],
        "rev-list",
        LOCAL_DEADLINE,
    )?;
    let held = lines(&held);
    let mut unpushed = detached::detached_commits(dir, host)?;
    unpushed.retain(|commit| !held.contains(commit));
    unpushed.extend(held);
    Ok(unpushed)
}

pub(super) fn stashes(checkout: &Path) -> Result<Vec<String>, Error> {
    let found = run(
        checkout,
        ["rev-parse", "--verify", "--quiet", "refs/stash"],
        "rev-parse",
        LOCAL_DEADLINE,
    )?;
    if !found.status.success() {
        return Ok(Vec::new());
    }
    let listed = run_ok(
        checkout,
        ["rev-list", "--walk-reflogs", "refs/stash", "--"],
        "rev-list",
        LOCAL_DEADLINE,
    )?;
    Ok(listed
        .lines()
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect())
}
