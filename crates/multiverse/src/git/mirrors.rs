//! The git commands for the bare mirrors that clones borrow objects from:
//! reading the origin that a mirror copies, making and fetching a mirror,
//! cloning from it, and copying its references into a clone.

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};

use super::contact::contact;
use super::{
    CHECKOUT_DEADLINE, LOCAL_DEADLINE, MIRROR_ORIGIN_KEY, concealed, mirror_record, run,
    run_in_mirror, run_ok, trimmed,
};
use crate::error::Error;
use crate::host::Host;
use crate::repo_url::{GitRemote, RepoUrl};
use crate::store;

/// Returns the mirror that `checkout` shares objects with, read from its
/// alternates file, or `None` when it shares none.
fn shared_mirror(checkout: &Path) -> Option<PathBuf> {
    let objects = checkout.join(".git").join("objects");
    let alternates = store::read_to_string(objects.join("info").join("alternates")).ok()?;
    alternates
        .lines()
        .map(|line| objects.join(line))
        .find_map(|path| path.parent().map(Path::to_path_buf))
}

/// Copies the heads and tags that the mirror of `checkout` holds into the
/// checkout's origin namespace of `host`, such as `refs/mxv/origin/`, so
/// that the count of unpushed commits treats them as pushed. The mirror holds origin's heads and tags as of
/// its last fetch, and the copy contacts no remote. Copies of refs that the
/// mirror no longer holds are removed.
pub(super) fn copy_mirror_refs(checkout: &Path, host: &Host) -> Result<(), Error> {
    let Some(mirror) = shared_mirror(checkout) else {
        return Ok(());
    };
    let origin = host.origin_namespace();
    let heads = format!("+refs/heads/*:{origin}heads/*");
    let tags = format!("+refs/tags/*:{origin}tags/*");
    run_ok(
        checkout,
        [
            OsStr::new("fetch"),
            OsStr::new("--quiet"),
            OsStr::new("--no-tags"),
            OsStr::new("--prune"),
            OsStr::new("--no-auto-gc"),
            OsStr::new("--no-write-fetch-head"),
            OsStr::new("--no-recurse-submodules"),
            mirror.as_os_str(),
            OsStr::new(&heads),
            OsStr::new(&tags),
        ],
        "fetch from mirror",
        LOCAL_DEADLINE,
    )
    .map(drop)
}

pub(super) fn origin_url(repository: &Path) -> Result<GitRemote, Error> {
    let origin = run(
        repository,
        ["remote", "get-url", "origin"],
        "remote get-url",
        LOCAL_DEADLINE,
    )?;
    let repository = repository.to_path_buf();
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

pub(super) fn fetch_mirror(mirror: &Path, url: &GitRemote, default: &str) -> Result<(), Error> {
    mirror_record::forget_refused_address(mirror, url)?;
    contact(
        run_in_mirror,
        mirror,
        [
            "fetch",
            "--quiet",
            "--prune",
            "--no-auto-gc",
            "--no-write-fetch-head",
            "--no-recurse-submodules",
            "--",
            url.for_git(),
            "+refs/heads/*:refs/heads/*",
            "+refs/tags/*:refs/tags/*",
        ],
        "fetch mirror",
    )?
    .map_err(|failed| mirror_record::fetch_failure(&failed, url, mirror))?;
    mirror_record::mark_fetched(mirror)?;
    let head = format!("refs/heads/{default}");
    run_in_mirror(
        mirror,
        ["symbolic-ref", "HEAD", head.as_str()],
        "symbolic-ref",
        LOCAL_DEADLINE,
    )?
    .ok("symbolic-ref", mirror)?;
    // The mirror keeps the URL, without a password, for a later fetch
    // of the short form.
    let recorded = url.url().to_string();
    run_in_mirror(
        mirror,
        ["config", MIRROR_ORIGIN_KEY, recorded.as_str()],
        "config",
        LOCAL_DEADLINE,
    )?
    .ok("config", mirror)
    .map(drop)
}

pub(super) fn remote_default(mirror: &Path, url: &GitRemote) -> Result<Option<String>, Error> {
    // The origin is read before the mirror may exist, and `ls-remote`
    // needs no repository, so it runs in the root directory.
    let listed = contact(
        run,
        Path::new("/"),
        ["ls-remote", "--symref", "--", url.for_git(), "HEAD"],
        "ls-remote",
    )?
    .map_err(|failed| mirror_record::fetch_failure(&failed, url, mirror))?;
    Ok(listed.lines().find_map(|line| {
        let (reference, name) = line.strip_prefix("ref: ")?.split_once('\t')?;
        let branch = reference.strip_prefix("refs/heads/")?;
        (name == "HEAD" && !branch.is_empty()).then(|| branch.to_owned())
    }))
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
    let options = concealed::CLONE_OPTIONS.map(OsStr::new);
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
