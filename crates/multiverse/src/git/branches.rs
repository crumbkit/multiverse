//! The git commands that read and change a repository's branches, and the
//! fetch that brings its copies of `origin`'s branches up to date.

use std::path::Path;

use super::contact::contact;
use super::shared_names::Held;
use super::{
    LOCAL_DEADLINE, MOST_LISTING_BYTES, Place, Reads, reported, run, run_ok, settings, trimmed,
};
use crate::backend::{OriginReport, RefHolder};
use crate::error::Error;
use crate::repo_url::{GitRemote, RepoUrl};

#[cfg(test)]
mod tests;

pub(super) fn fetch(repository: &Path) -> Result<OriginReport, Error> {
    let operation = "fetch origin";
    // The merged check needs only origin's refs, and a submodule's
    // origin is another host than the one an error names. A proxy that
    // the clone's own config names gives way to the person's, as
    // `settings` describes.
    let proxy =
        settings::proxy(repository).map_err(|unknown| unknown.error(operation, repository))?;
    let options = reported::options(RefHolder::Repository(repository))?;
    let mut args = vec!["fetch"];
    args.extend(options);
    args.extend(["--no-recurse-submodules", "origin"]);
    let fetch = || {
        contact(
            |dir: &Path, args: &[&str], operation, deadline| {
                proxy.run(dir, args, operation, deadline)
            },
            repository,
            args.as_slice(),
            operation,
        )
    };
    let mut fetched = fetch()?;
    // Another sweep, an editor or a person can fetch in the same clone at
    // the same time. git then refuses to move a reference that the other
    // fetch has moved. A second fetch finds the reference where the origin
    // has it. A lock would not stop a fetch that mxv did not start.
    if matches!(&fetched, Err(failed) if failed.found_a_moved_reference()) {
        fetched = fetch()?;
    }
    let failed = match fetched {
        Ok(printed) => {
            let named = |held: Vec<Held>| held.into_iter().map(|held| (held.name, held.object));
            let reported =
                reported::read(options, &printed, MOST_LISTING_BYTES).map_err(|message| {
                    Error::CommandFailed {
                        operation,
                        dir: repository.to_path_buf(),
                        code: None,
                        message,
                    }
                })?;
            return Ok(OriginReport::new(
                reported.map(|held| named(held).collect()),
            ));
        }
        Err(failed) => failed,
    };
    // The URL is read only after a failure, so a fetch that succeeds
    // costs no second command. An error about a URL that cannot be read
    // names no host.
    let url = run(
        repository,
        ["remote", "get-url", "origin"],
        "remote get-url",
        LOCAL_DEADLINE,
    )
    .ok()
    .filter(|origin| origin.status.success())
    .and_then(|origin| RepoUrl::from_remote(&trimmed(&origin.stdout)).ok());
    let url = url.as_ref().map(GitRemote::url);
    let failed = failed.through(url.and_then(|url| proxy.named_for(repository, url)));
    Err(failed.about(url, |message| Error::CommandFailed {
        operation,
        dir: repository.to_path_buf(),
        code: failed.code,
        message,
    }))
}

pub(super) fn base<'a>(at: impl Into<Place<'a>>) -> Result<String, Error> {
    let at = at.into();
    let head = run(
        at,
        ["symbolic-ref", "--quiet", "refs/remotes/origin/HEAD"],
        "symbolic-ref",
        LOCAL_DEADLINE,
    )?;
    if head.status.success() {
        let base = trimmed(&head.stdout);
        if !base.is_empty() {
            return Ok(base);
        }
    }
    for candidate in ["main", "master"] {
        let reference = format!("refs/remotes/origin/{candidate}");
        let found = run(
            at,
            ["rev-parse", "--verify", "--quiet", reference.as_str()],
            "rev-parse",
            LOCAL_DEADLINE,
        )?;
        if found.status.success() {
            return Ok(reference);
        }
    }
    let branches = run_ok(
        at,
        [
            "for-each-ref",
            "--count=1",
            "--format=%(refname)",
            "refs/remotes/origin/",
        ],
        "for-each-ref",
        LOCAL_DEADLINE,
    )?;
    let repository = at.dir().to_path_buf();
    if branches.trim().is_empty() {
        Err(Error::EmptyOrigin { repository })
    } else {
        Err(Error::NoDefaultBranch { repository })
    }
}

pub(super) fn branch_tip<'a>(
    at: impl Into<Place<'a>>,
    branch: &str,
) -> Result<Option<String>, Error> {
    let reference = format!("refs/heads/{branch}");
    let found = run(
        at,
        ["rev-parse", "--verify", "--quiet", reference.as_str()],
        "rev-parse",
        LOCAL_DEADLINE,
    )?;
    Ok(found
        .status
        .success()
        .then(|| trimmed(&found.stdout))
        .filter(|tip| !tip.is_empty()))
}

pub(super) fn create_branch(
    repository: &Path,
    branch: &str,
    base: &str,
) -> Result<Option<String>, Error> {
    let target = format!("{base}^{{commit}}");
    let commit = run_ok(
        repository,
        ["rev-parse", "--verify", "--quiet", target.as_str()],
        "rev-parse",
        LOCAL_DEADLINE,
    )?;
    let commit = trimmed(&commit);
    let reference = format!("refs/heads/{branch}");
    // An empty old value makes `update-ref` refuse when the reference
    // already exists, so creating the branch and checking that it is
    // new happen in one step.
    let created = run(
        repository,
        ["update-ref", reference.as_str(), commit.as_str(), ""],
        "update-ref",
        LOCAL_DEADLINE,
    )?;
    if created.status.success() {
        return Ok(Some(commit));
    }
    if branch_tip(repository, branch)?.is_some() {
        return Ok(None);
    }
    Err(created.failure("update-ref", repository))
}

pub(super) fn unmerged_commits(
    repository: &Path,
    revision: &str,
    base: &str,
) -> Result<Option<u32>, Error> {
    let target = format!("{base}^{{commit}}");
    let found = run(
        repository,
        ["rev-parse", "--verify", "--quiet", target.as_str()],
        "rev-parse",
        LOCAL_DEADLINE,
    )?;
    if !found.status.success() {
        return Ok(None);
    }
    let range = format!("{base}..{revision}");
    let args = ["rev-list", "--count", range.as_str(), "--"];
    let counted = Reads::found_from(repository).run_ok(&args, "rev-list")?;
    Ok(Some(count(&counted)))
}

pub(super) fn stray_commits(dir: &Path, revision: &str) -> Result<u32, Error> {
    let args = [
        "rev-list",
        "--count",
        revision,
        "--not",
        "--branches",
        "--tags",
        "--remotes",
        "--",
    ];
    let counted = Reads::found_from(dir).run_ok(&args, "rev-list")?;
    Ok(count(&counted))
}

pub(super) fn delete_branch_at(repository: &Path, branch: &str, commit: &str) -> Result<(), Error> {
    let reference = format!("refs/heads/{branch}");
    run_ok(
        repository,
        ["update-ref", "-d", reference.as_str(), commit],
        "update-ref -d",
        LOCAL_DEADLINE,
    )
    .map(drop)
}

/// Returns the number that `git rev-list --count` printed, or `u32::MAX`
/// when git printed something else, so a caller that guards commits treats
/// an unreadable count as commits that would be lost.
fn count(printed: &str) -> u32 {
    printed.trim().parse().unwrap_or(u32::MAX)
}
