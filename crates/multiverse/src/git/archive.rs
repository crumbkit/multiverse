//! The git commands that only `mxv archive` and `mxv restore` run: the ones
//! for the references and commits that an archive pins and the checkouts
//! that a restore makes from them. [`wip`] and [`upstream`](mod@upstream)
//! hold the others.

use std::ffi::{OsStr, OsString};
use std::path::Path;

use super::origin_holds::OriginHolds;
use super::unpushed::{Upstream, stash_tip};
use super::{
    CHECKOUT_DEADLINE, FETCH_DEADLINE, LOCAL_DEADLINE, RAW_NAMES, Reads, detached, lines, run,
    run_in_holder, run_in_mirror, run_ok, run_unswayed, trimmed,
};
use crate::backend::{RefHolder, StashEntry};
use crate::error::Error;
use crate::host::Host;
use crate::printable::in_quotes;

mod left_out;
mod upstream;
mod wip;

pub(super) use upstream::{remove_origin, set_upstream, upstream, upstream_remote};
pub(super) use wip::{apply_wip, index_file, wip_trees, write_wip};

/// The configuration that makes git sync references and loose objects before
/// it reports success, so a pin survives a power cut. The components add to
/// git's default, which syncs packs and leaves out both of these. The
/// components are named because git documents the aggregate `committed` as
/// covering only objects.
pub(super) const DURABLE: &str = "core.fsync=reference,loose-object";

/// Points `reference` in `repository` at `commit`, durably.
pub(super) fn write_ref(repository: &Path, reference: &str, commit: &str) -> Result<(), Error> {
    run_ok(
        repository,
        ["-c", DURABLE, "update-ref", reference, commit],
        "update-ref",
        LOCAL_DEADLINE,
    )
    .map(drop)
}

/// Fetches each object of `refs` from `checkout` into its reference of
/// `mirror`, durably, and checks that each reference then names its
/// object. A fetch from a local repository may name an object that no
/// reference of that repository names.
pub(super) fn fetch_into_mirror(
    mirror: &Path,
    checkout: &Path,
    refs: &[(String, String)],
) -> Result<(), Error> {
    if refs.is_empty() {
        return Ok(());
    }
    let mut args: Vec<OsString> = [
        "-c",
        DURABLE,
        "fetch",
        "--quiet",
        "--no-tags",
        "--no-auto-gc",
        "--no-write-fetch-head",
        "--no-recurse-submodules",
    ]
    .map(OsString::from)
    .to_vec();
    args.push(checkout.as_os_str().to_owned());
    args.extend(
        refs.iter()
            .map(|(reference, object)| OsString::from(format!("+{object}:{reference}"))),
    );
    run_in_mirror(mirror, args, "fetch into mirror", FETCH_DEADLINE)?
        .ok("fetch into mirror", mirror)?;
    let mut args = vec!["rev-parse".to_owned()];
    args.extend(refs.iter().map(|(reference, _)| reference.clone()));
    let named =
        lines(&run_in_mirror(mirror, args, "rev-parse", LOCAL_DEADLINE)?.ok("rev-parse", mirror)?);
    for (index, (reference, object)) in refs.iter().enumerate() {
        let found = named.get(index).map_or("", String::as_str);
        if found != object {
            return Err(Error::CommandFailed {
                operation: "fetch into mirror",
                dir: mirror.to_path_buf(),
                code: None,
                message: format!(
                    "the pin {reference} names {found}, and the checkout held {object}",
                    found = in_quotes(&found),
                    object = in_quotes(&object),
                    reference = in_quotes(&reference)
                ),
            });
        }
    }
    Ok(())
}

/// Returns each reference below `prefix` in the repository that `holder`
/// names, without the prefix, with the object that it names. A mirror gives the
/// names of its branches and tags as the origin wrote them.
pub(super) fn refs_under(
    holder: RefHolder<'_>,
    prefix: &str,
) -> Result<Vec<(String, String)>, Error> {
    let of_origin = ["refs/heads/", "refs/tags/"]
        .iter()
        .any(|kind| prefix.starts_with(kind));
    let raw: &[&str] = match holder {
        RefHolder::Mirror(_) if of_origin => &RAW_NAMES,
        RefHolder::Mirror(_) | RefHolder::Repository(_) => &[],
    };
    let list = ["for-each-ref", "--format=%(objectname) %(refname)", prefix];
    let listed = run_in_holder(
        holder,
        raw.iter().chain(&list),
        "for-each-ref",
        LOCAL_DEADLINE,
    )?
    .ok("for-each-ref", holder.path())?;
    Ok(lines(&listed)
        .iter()
        .filter_map(|line| {
            let (object, name) = line.split_once(' ')?;
            Some((name.strip_prefix(prefix)?.to_owned(), object.to_owned()))
        })
        .collect())
}

/// Returns each stash entry of `checkout`, newest first.
pub(super) fn stash_entries(checkout: &Path) -> Result<Vec<StashEntry>, Error> {
    let Some(tip) = stash_tip(checkout)? else {
        return Ok(Vec::new());
    };
    let listed = run_ok(
        checkout,
        [
            "log",
            "--no-show-signature",
            "--walk-reflogs",
            "--format=%H%x00%gs",
            "refs/stash",
            "--",
        ],
        "log -g",
        LOCAL_DEADLINE,
    )?;
    let mut entries: Vec<StashEntry> = lines(&listed)
        .iter()
        .filter_map(|line| {
            let (commit, message) = line.split_once('\0')?;
            Some(StashEntry {
                commit: commit.to_owned(),
                message: message.to_owned(),
            })
        })
        .collect();
    // The reflog can be gone, and the stash still names its newest entry.
    if !entries.iter().any(|entry| entry.commit == tip) {
        let subject = ["log", "--no-show-signature", "-1", "--format=%s"];
        let subject = subject.into_iter().chain([tip.as_str(), "--"]);
        let message = trimmed(&run_ok(checkout, subject, "log", LOCAL_DEADLINE)?);
        let commit = tip;
        entries.insert(0, StashEntry { commit, message });
    }
    Ok(entries)
}

/// Returns the commits of `checkout` that `origin` does not hold and that
/// neither `HEAD` nor `kept` reaches, each one that no other of them
/// reaches, as [`Backend::orphans`](crate::backend::Backend::orphans)
/// describes.
pub(super) fn orphans(
    checkout: &Path,
    kept: &[String],
    shared: bool,
    host: &Host,
) -> Result<Vec<String>, Error> {
    let mut held: Vec<String> = vec!["--not".to_owned(), "HEAD".to_owned()];
    held.extend(kept.iter().cloned());
    let mut found = Vec::new();
    let reads = Reads::found_from(checkout);
    let origin = OriginHolds::of(checkout, host)?;
    let upstream = Upstream::Origin(&origin);
    if !shared {
        // Every reference counts except the copies of other repositories'
        // branches. A stash, a branch, a tag and a per-worktree reference
        // are in `kept`, so what is left is what notes and other references
        // such as `refs/backup/x` keep.
        let mut args: Vec<String> = [
            "rev-list",
            "--exclude=refs/remotes/*",
            "--exclude=refs/prefetch/*",
        ]
        .map(str::to_owned)
        .to_vec();
        args.push(format!("--exclude={}*", origin.namespace()));
        args.push("--all".to_owned());
        args.extend(held.iter().cloned());
        let input = upstream.name_in(&mut args, "^");
        args.push("--".to_owned());
        found.extend(lines(&reads.run_fed_ok(&args, input, "rev-list")?));
    }
    let detached = detached::detached_commits(reads, upstream)?;
    if !detached.is_empty() {
        let mut args: Vec<String> = vec!["rev-list".to_owned(), "--ignore-missing".to_owned()];
        args.extend(detached.iter().cloned());
        args.extend(held.iter().cloned());
        args.push("--".to_owned());
        let unreached = lines(&reads.run_ok(&args, "rev-list")?);
        for commit in detached {
            if unreached.contains(&commit) && !found.contains(&commit) {
                found.push(commit);
            }
        }
    }
    if found.len() > 1 {
        // Each commit that no other found commit reaches is one that the
        // parents of the found commits do not reach. The list goes on
        // standard input, because a long local history would not fit on a
        // command line.
        let mut input = String::new();
        for commit in &found {
            input.push_str(commit);
            input.push_str("\n^");
            input.push_str(commit);
            input.push_str("^@\n");
        }
        found = lines(&run_unswayed(
            RefHolder::Repository(checkout),
            ["rev-list", "--stdin"],
            Some(input.into_bytes()),
            "rev-list",
        )?);
    }
    found.sort_unstable();
    Ok(found)
}

/// Returns the tree of `commit` in the repository at `dir`.
pub(super) fn tree_of(dir: &Path, commit: &str) -> Result<String, Error> {
    let target = format!("{commit}^{{tree}}");
    let tree = run_ok(
        dir,
        ["rev-parse", "--verify", "--quiet", target.as_str()],
        "rev-parse",
        LOCAL_DEADLINE,
    )?;
    Ok(trimmed(&tree))
}

/// Adds `commit` to the stash of `checkout` as its newest entry.
pub(super) fn store_stash(checkout: &Path, commit: &str, message: &str) -> Result<(), Error> {
    run_ok(
        checkout,
        ["stash", "store", "--quiet", "-m", message, commit],
        "stash store",
        LOCAL_DEADLINE,
    )
    .map(drop)
}

/// Creates `reference` at `object` in `dir` unless it exists, and reports
/// whether it created it.
pub(super) fn create_ref(dir: &Path, reference: &str, object: &str) -> Result<bool, Error> {
    // An empty old value makes `update-ref` refuse when the reference
    // already exists, so the check and the creation are one step.
    let created = run(
        dir,
        ["-c", DURABLE, "update-ref", reference, object, ""],
        "update-ref",
        LOCAL_DEADLINE,
    )?;
    if created.status.success() {
        return Ok(true);
    }
    let exists = run(
        dir,
        ["rev-parse", "--verify", "--quiet", reference],
        "rev-parse",
        LOCAL_DEADLINE,
    )?;
    if exists.status.success() {
        return Ok(false);
    }
    Err(created.failure("update-ref", dir))
}

/// Deletes `reference` of the repository that `holder` names.
pub(super) fn delete_ref(holder: RefHolder<'_>, reference: &str) -> Result<(), Error> {
    run_in_holder(
        holder,
        ["update-ref", "-d", reference],
        "update-ref -d",
        LOCAL_DEADLINE,
    )?
    .ok("update-ref -d", holder.path())
    .map(drop)
}

/// Returns the commit that `revision` names in the repository that
/// `holder` names, or `None` when it names none.
pub(super) fn resolve_commit(
    holder: RefHolder<'_>,
    revision: &str,
) -> Result<Option<String>, Error> {
    let target = format!("{revision}^{{commit}}");
    let found = run_in_holder(
        holder,
        ["rev-parse", "--verify", "--quiet", target.as_str()],
        "rev-parse",
        LOCAL_DEADLINE,
    )?;
    Ok(found
        .status
        .success()
        .then(|| trimmed(&found.stdout))
        .filter(|commit| !commit.is_empty()))
}

/// Returns the commits of `revision` in `dir` that `origin` does not hold.
pub(super) fn local_only_commits(
    dir: &Path,
    revision: &str,
    host: &Host,
) -> Result<Vec<String>, Error> {
    let origin = OriginHolds::of(dir, host)?;
    let mut args = ["rev-list", revision, "--not"].map(str::to_owned).to_vec();
    let input = Upstream::Origin(&origin).name_in(&mut args, "^");
    args.push("--".to_owned());
    let listed = Reads::found_from(dir).run_fed_ok(&args, input, "rev-list")?;
    Ok(lines(&listed))
}

/// Points the entry of `repository` for the worktree at `checkout` at that
/// directory again.
pub(super) fn repair_checkout(repository: &Path, checkout: &Path) -> Result<(), Error> {
    run_ok(
        repository,
        [
            OsStr::new("worktree"),
            OsStr::new("repair"),
            checkout.as_os_str(),
        ],
        "worktree repair",
        LOCAL_DEADLINE,
    )
    .map(drop)
}

/// Makes a worktree of `repository` at `checkout`, detached at `commit`.
pub(super) fn add_detached_checkout(
    repository: &Path,
    checkout: &Path,
    commit: &str,
) -> Result<String, Error> {
    run_ok(
        repository,
        [
            OsStr::new("worktree"),
            OsStr::new("add"),
            OsStr::new("--quiet"),
            OsStr::new("--detach"),
            checkout.as_os_str(),
            OsStr::new(commit),
        ],
        "worktree add",
        CHECKOUT_DEADLINE,
    )?;
    Ok(commit.to_owned())
}

/// Detaches the `HEAD` of `checkout` at `commit`.
pub(super) fn detach_head(checkout: &Path, commit: &str) -> Result<String, Error> {
    run_ok(
        checkout,
        ["checkout", "--quiet", "--detach", commit, "--"],
        "checkout",
        CHECKOUT_DEADLINE,
    )?;
    Ok(commit.to_owned())
}
