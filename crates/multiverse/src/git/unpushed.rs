//! Finds the commits and stashes that only a checkout holds.

use std::path::Path;

use super::modules::git_dirs;
use super::origin_copies::copy_mirror_refs;
use super::{LOCAL_DEADLINE, detached, lines, run, run_ok};
use crate::error::Error;
use crate::host::Host;

/// Returns the pattern of the copies of the heads and tags of a clone's
/// mirror below `host`'s origin namespace, such as
/// `--glob=refs/mxv/origin/*`, as the mirror held them when the clone was
/// last counted, as [`copy_mirror_refs`] writes them. Earlier versions of mxv also kept copies of origin's tags
/// and notes there.
pub(super) fn origin_refs(host: &Host) -> String {
    format!("--glob={}*", host.origin_namespace())
}

pub(super) fn unpushed_commits(checkout: &Path, host: &Host) -> Result<Vec<String>, Error> {
    let mut unpushed = Vec::new();
    copy_mirror_refs(checkout, host)?;
    let origin = origin_refs(host);
    for dir in git_dirs(checkout)? {
        let held = run_ok(
            &dir,
            [
                "rev-list",
                "HEAD",
                "--branches",
                "--tags",
                "--glob=refs/notes/*",
                "--not",
                "--remotes=origin",
                &origin,
                "--",
            ],
            "rev-list",
            LOCAL_DEADLINE,
        )?;
        let held = lines(&held);
        let detached = detached::detached_commits(&dir, host)?;
        unpushed.extend(detached.into_iter().filter(|commit| !held.contains(commit)));
        unpushed.extend(held);
    }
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
