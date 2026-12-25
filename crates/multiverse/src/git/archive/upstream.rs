//! Reads and sets the upstream of a branch, and deletes the remote `origin`
//! of a clone.

use std::path::Path;

use crate::error::Error;
use crate::git::{LOCAL_DEADLINE, run, run_ok, trimmed};

/// Deletes the remote `origin` of `checkout`.
pub(in crate::git) fn remove_origin(checkout: &Path) -> Result<(), Error> {
    run_ok(
        checkout,
        ["remote", "remove", "origin"],
        "remote remove",
        LOCAL_DEADLINE,
    )
    .map(drop)
}

/// Returns the value of the configuration key `key` in `checkout`, or
/// `None` when it has none.
fn config_value(checkout: &Path, key: &str) -> Result<Option<String>, Error> {
    let found = run(checkout, ["config", "--get", key], "config", LOCAL_DEADLINE)?;
    Ok(found
        .status
        .success()
        .then(|| trimmed(&found.stdout))
        .filter(|value| !value.is_empty()))
}

/// Returns the remote branch that `branch` of `checkout` tracks.
pub(in crate::git) fn upstream(checkout: &Path, branch: &str) -> Result<Option<String>, Error> {
    config_value(checkout, &format!("branch.{branch}.merge"))
}

/// Returns the remote that `branch` of `checkout` tracks a branch of.
pub(in crate::git) fn upstream_remote(
    checkout: &Path,
    branch: &str,
) -> Result<Option<String>, Error> {
    config_value(checkout, &format!("branch.{branch}.remote"))
}

/// Makes `branch` of `checkout` track the branch `merge` of `remote`.
pub(in crate::git) fn set_upstream(
    checkout: &Path,
    branch: &str,
    remote: &str,
    merge: &str,
) -> Result<(), Error> {
    let remote_key = format!("branch.{branch}.remote");
    let merge_key = format!("branch.{branch}.merge");
    for (key, value) in [(remote_key.as_str(), remote), (merge_key.as_str(), merge)] {
        run_ok(checkout, ["config", key, value], "config", LOCAL_DEADLINE)?;
    }
    Ok(())
}
