//! The listing of an origin's references: its default branch, its branches
//! and the head of one pull request.
//!
//! `git ls-remote` prints one line for each reference, `<id>\t<name>`, and
//! with `--symref` a line `ref: <target>\t<name>` before a symbolic one.
//! A pattern matches the end of a name from a slash on, so `refs/heads/*`
//! also matches `refs/x/refs/heads/y`. [`read`] therefore keeps only `HEAD`,
//! the one reference of the pull request and the names that start with
//! `refs/heads/`.
//!
//! The listing never uses `--branches` or `--heads`: with either, git asks
//! the origin for its branches alone, and the pull request is missing.

use std::num::NonZeroU64;
use std::path::Path;

use super::contact::contact;
use super::{MOST_LISTING_BYTES, mirror_record, run_keeping};
use crate::backend::OriginHeads;
use crate::error::Error;
use crate::repo_url::GitRemote;

#[cfg(test)]
mod tests;

/// Returns the reference by which GitHub names the head of the pull request
/// `number`.
fn pull_request_reference(number: NonZeroU64) -> String {
    format!("refs/pull/{number}/head")
}

/// Reads `listed`, what `git ls-remote --symref` printed, where `pull` is
/// the reference of the pull request that the caller asked about.
fn read(listed: &str, pull: Option<&str>) -> OriginHeads {
    let mut heads = OriginHeads::default();
    for line in listed.lines() {
        let Some((value, name)) = line.split_once('\t') else {
            continue;
        };
        if let Some(target) = value.strip_prefix("ref: ") {
            if name == "HEAD" {
                heads.default = target
                    .strip_prefix("refs/heads/")
                    .filter(|branch| !branch.is_empty())
                    .map(str::to_owned);
            }
        } else if let Some(branch) = name.strip_prefix("refs/heads/") {
            heads.branches.push((branch.to_owned(), value.to_owned()));
        } else if Some(name) == pull {
            heads.pull_request = Some(value.to_owned());
        }
    }
    heads
}

/// Lists the branches of the origin at `url`, and the head of the pull
/// request `number` when one is given. `mirror` is the mirror that a failure
/// names.
pub(super) fn origin_heads(
    mirror: &Path,
    url: &GitRemote,
    number: Option<NonZeroU64>,
) -> Result<OriginHeads, Error> {
    listed_within(mirror, url, number, MOST_LISTING_BYTES)
}

/// Lists as [`origin_heads`] does, and refuses a listing of `most` bytes or
/// more. git's output is cut there, and the pull requests follow the
/// branches, so a listing that was cut could hide the one that was asked
/// for.
fn listed_within(
    mirror: &Path,
    url: &GitRemote,
    number: Option<NonZeroU64>,
    most: u64,
) -> Result<OriginHeads, Error> {
    let pull = number.map(pull_request_reference);
    let mut args = vec![
        "ls-remote",
        "--symref",
        "--",
        url.for_git(),
        "HEAD",
        "refs/heads/*",
    ];
    args.extend(pull.as_deref());
    // `ls-remote` needs no repository, and the mirror may not exist yet, so
    // it runs in the root directory.
    let listed = contact(
        |dir: &Path, args: Vec<&str>, operation, deadline| {
            run_keeping(dir, args, operation, deadline, most)
        },
        Path::new("/"),
        args,
        "ls-remote",
    )?
    .map_err(|failed| mirror_record::fetch_failure(&failed, url, mirror))?;
    if u64::try_from(listed.len()).unwrap_or(u64::MAX) >= most {
        return Err(Error::MirrorFetchFailed {
            origin: Box::new(url.url().clone()),
            mirror: mirror.to_path_buf(),
            message: format!(
                "the origin lists its references in {most} bytes or more, and mxv reads no longer list"
            ),
            record_removed: false,
        });
    }
    Ok(read(&listed, pull.as_deref()))
}
