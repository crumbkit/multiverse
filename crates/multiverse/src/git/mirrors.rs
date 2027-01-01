//! The git commands for the bare mirrors that clones borrow objects from:
//! reading the origin that a mirror copies, making and fetching a mirror,
//! and cloning from it.

use std::collections::HashSet;
use std::ffi::OsStr;
use std::fs;
use std::path::Path;

use super::archive::DURABLE;
use super::contact::{Failed, contact};
use super::heads::origin_names;
use super::shared_names::{Held, delete_each, gone_beside_another, listed, share_a_file};
use super::{
    CHECKOUT_DEADLINE, LOCAL_DEADLINE, MOST_LISTING_BYTES, Place, RAW_NAMES, clone_state,
    mirror_record, reported, run, run_in_mirror, run_keeping, run_ok, trimmed,
};
use crate::address::{Address, ChosenBy};
use crate::backend::RefHolder;
use crate::error::Error;
use crate::folded::folded;
use crate::repo_url::{GitRemote, RepoUrl};

pub(super) fn origin_url<'a>(at: impl Into<Place<'a>>) -> Result<GitRemote, Error> {
    let at = at.into();
    let origin = run(
        at,
        ["remote", "get-url", "origin"],
        "remote get-url",
        LOCAL_DEADLINE,
    )?;
    let repository = at.dir().to_path_buf();
    if !origin.status.success() {
        return Err(Error::NoOrigin { repository });
    }
    RepoUrl::from_remote(&trimmed(&origin.stdout)).map_err(|refusal| Error::OriginRefused {
        repository,
        refusal,
    })
}

pub(super) fn prepare_mirror(mirror: &Path) -> Result<(), Error> {
    fs::create_dir_all(mirror).map_err(|source| Error::Unwritable {
        path: mirror.to_path_buf(),
        source,
    })?;
    if !mirror.join("HEAD").is_file() {
        // An empty `--template=` copies no template, so the mirror has
        // no hooks.
        run_in_mirror(
            mirror,
            ["init", "--quiet", "--bare", "--template="],
            "init --bare",
            LOCAL_DEADLINE,
        )?
        .ok("init --bare", mirror)?;
    }
    for (key, value) in [
        ("gc.auto", "0"),
        ("gc.pruneExpire", "never"),
        ("maintenance.auto", "false"),
    ] {
        run_in_mirror(mirror, ["config", key, value], "config", LOCAL_DEADLINE)?
            .ok("config", mirror)?;
    }
    Ok(())
}

/// The branches and tags that the origin reported during a fetch, or `None` when
/// git makes no report.
type Reported = Option<Vec<Held>>;

/// Lists the branches and tags of `mirror`, each name as the origin wrote it.
fn names(mirror: &Path) -> Result<Vec<Held>, Error> {
    let options = [&["--git-dir=."] as &[_], &RAW_NAMES].concat();
    let kinds = ["refs/heads/".to_owned(), "refs/tags/".to_owned()];
    listed(mirror, &options, &kinds)
}

/// Writes each reference of `mirror` into its one file of packed references,
/// where two names that differ only in letter case or in their Unicode form stay
/// apart on every file system.
fn pack(mirror: &Path) -> Result<(), Error> {
    let args = ["-c", DURABLE, "pack-refs", "--all"];
    let args = RAW_NAMES.iter().chain(&args);
    run_in_mirror(mirror, args, "pack-refs", LOCAL_DEADLINE)?
        .ok("pack-refs", mirror)
        .map(drop)
}

/// Returns the failure of a fetch of `mirror` from `url` that `message` tells.
fn fetch_failed(mirror: &Path, url: &GitRemote, message: String) -> Error {
    Error::MirrorFetchFailed {
        origin: Box::new(url.url().clone()),
        mirror: mirror.to_path_buf(),
        message,
        record_removed: false,
    }
}

/// Brings every branch and tag of the origin at `url` into `mirror` and
/// removes those that the origin no longer has. It returns the branches and tags
/// that the origin reported, or `None` when this git reports none.
fn fetch_all(mirror: &Path, url: &GitRemote) -> Result<Result<Reported, Failed>, Error> {
    // A file system that ignores case keeps the references `Fix` and `fix`
    // in one file, so a fetch that brings `fix` would silently move `Fix` to
    // its commit. Once `Fix` stands in the one file of packed references, the
    // two names stay apart. A fetch that writes both at once fails.
    pack(mirror)?;
    let options = reported::options(RefHolder::Mirror(mirror))?;
    let mut args = vec!["--git-dir=."];
    args.extend(RAW_NAMES);
    args.push("fetch");
    args.extend(options);
    args.extend([
        "--prune",
        "--no-auto-gc",
        "--no-write-fetch-head",
        "--no-recurse-submodules",
        "--",
        url.for_git(),
        "+refs/heads/*:refs/heads/*",
        "+refs/tags/*:refs/tags/*",
    ]);
    let fetched = contact(
        |mirror: &Path, args: Vec<&str>, operation, deadline| {
            run_keeping(mirror, args, operation, deadline, MOST_LISTING_BYTES)
        },
        mirror,
        args,
        "fetch mirror",
    )?;
    let printed = match fetched {
        Ok(printed) => printed,
        Err(failed) => return Ok(Err(failed)),
    };
    // A read of one name then finds it in the packed file as well.
    pack(mirror)?;
    reported::read(options, &printed, MOST_LISTING_BYTES)
        .map(Ok)
        .map_err(|message| fetch_failed(mirror, url, message))
}

/// Brings `mirror` up to date as [`fetch_all`] does, and compares it with what
/// the origin reported. When a branch or tag differs, it fetches once more, and
/// fails when one still differs. Without a report, it fetches once more when two
/// names of the mirror differ only in letter case or in their Unicode form, and
/// compares nothing.
fn fetch_all_right(mirror: &Path, url: &GitRemote) -> Result<Result<(), Failed>, Error> {
    for _ in 0..2 {
        let reported = match fetch_all(mirror, url)? {
            Ok(reported) => reported,
            Err(failed) => return Ok(Err(failed)),
        };
        let held = names(mirror)?;
        let Some(reported) = reported else {
            if share_a_file(held.iter().map(|held| held.name.as_str())) {
                return fetch_all(mirror, url).map(|fetched| fetched.map(drop));
            }
            return Ok(Ok(()));
        };
        let same = |held: Vec<Held>| held.into_iter().collect::<HashSet<Held>>();
        if same(held) == same(reported) {
            return Ok(Ok(()));
        }
    }
    Err(fetch_failed(
        mirror,
        url,
        "after two fetches, the branches and tags of the mirror still differ from those that origin reported; run the command again in case another command changed the mirror at the same time, and when it fails again, check whether origin has two names that differ only in letter case or in their Unicode form, because the file system of the mirror can need one file for both".to_owned(),
    ))
}

/// Deletes from `mirror` the branches and tags that the origin at `url` no
/// longer has and whose names differ only in letter case or in their Unicode form
/// from another one of the mirror, which one fetch cannot remove on a file system
/// that ignores both. It reports whether there was one and it deleted all of them.
///
/// It asks the origin only when the mirror holds two such names, and deletes
/// nothing when it cannot learn every name of the origin.
fn delete_gone_names(mirror: &Path, url: &GitRemote) -> bool {
    let Ok(held) = names(mirror) else {
        return false;
    };
    let mut spellings = HashSet::new();
    if held.iter().all(|held| spellings.insert(folded(&held.name))) {
        return false;
    }
    let Some(kept) = origin_names(url) else {
        return false;
    };
    let gone = gone_beside_another(&held, &kept);
    !gone.is_empty() && delete_each(mirror, &gone).is_ok()
}

pub(super) fn fetch_mirror(mirror: &Path, from: &Address, default: &str) -> Result<(), Error> {
    let url = &from.url;
    mirror_record::forget_refused_address(mirror, url)?;
    if let Err(failed) = fetch_all_right(mirror, url)? {
        let failed = if failed.can_be_about_names() && delete_gone_names(mirror, url) {
            fetch_all_right(mirror, url)?
        } else {
            Err(failed)
        };
        failed.map_err(|failed| mirror_record::fetch_failure(&failed, url, mirror))?;
    }
    mirror_record::mark_fetched(mirror)?;
    let head = format!("refs/heads/{default}");
    run_in_mirror(
        mirror,
        RAW_NAMES.iter().chain(&["symbolic-ref", "HEAD", &head]),
        "symbolic-ref",
        LOCAL_DEADLINE,
    )?
    .ok("symbolic-ref", mirror)?;
    match from.chosen_by {
        ChosenBy::Person => mirror_record::record(mirror, url),
        ChosenBy::Committed => Ok(()),
    }
}

pub(super) fn mirror_default(mirror: &Path) -> Result<Option<String>, Error> {
    if !mirror.join("HEAD").is_file() || mirror_record::records_a_refused_address(mirror)? {
        return Ok(None);
    }
    let head = run_in_mirror(
        mirror,
        ["symbolic-ref", "--quiet", "HEAD"],
        "symbolic-ref",
        LOCAL_DEADLINE,
    )?;
    let reference = trimmed(&head.stdout);
    let Some(branch) = reference
        .strip_prefix("refs/heads/")
        .filter(|_| head.status.success())
    else {
        return Ok(None);
    };
    let found = run_in_mirror(
        mirror,
        ["rev-parse", "--verify", "--quiet", reference.as_str()],
        "rev-parse",
        LOCAL_DEADLINE,
    )?;
    Ok(found.status.success().then(|| branch.to_owned()))
}

pub(super) fn clone_mirror(mirror: &Path, checkout: &Path, url: &GitRemote) -> Result<(), Error> {
    let parent = checkout.parent().unwrap_or(checkout);
    let options = clone_state::CLONE_OPTIONS.map(OsStr::new);
    let paths = [OsStr::new("--"), mirror.as_os_str(), checkout.as_os_str()];
    run_ok(
        parent,
        [OsStr::new("clone")]
            .into_iter()
            .chain(options)
            .chain(paths),
        "clone --shared",
        CHECKOUT_DEADLINE,
    )?;
    run_ok(
        checkout,
        ["remote", "set-url", "--", "origin", &url.url().to_string()],
        "remote set-url",
        LOCAL_DEADLINE,
    )
    .map(drop)
}
