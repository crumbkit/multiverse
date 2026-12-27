//! What a bare mirror records: the URL that the person last chose for it, in
//! the config key [`MIRROR_ORIGIN_KEY`], and the time of its last fetch, in the
//! modification time of `FETCH_HEAD`.

use std::path::Path;

use super::contact::Failed;
use super::{LOCAL_DEADLINE, MIRROR_ORIGIN_KEY, run_in_mirror, trimmed};
use crate::error::Error;
use crate::repo_url::{GitRemote, RepoUrl};
use crate::store;

/// Returns the URL that the config of `mirror` records, or `None` when the
/// mirror does not exist or records none.
pub(super) fn recorded(mirror: &Path) -> Result<Option<String>, Error> {
    if !mirror.join("HEAD").is_file() {
        return Ok(None);
    }
    let found = run_in_mirror(
        mirror,
        ["config", "--get", MIRROR_ORIGIN_KEY],
        "config",
        LOCAL_DEADLINE,
    )?;
    let url = trimmed(&found.stdout);
    Ok((found.status.success() && !url.is_empty()).then_some(url))
}

/// Returns the URL that the config of `mirror` records, or `None` when the
/// config is readable and records none. Unlike [`recorded`], it fails when git
/// cannot read the config, so the caller can tell the two apart.
pub(crate) fn chosen_address(mirror: &Path) -> Result<Option<String>, Error> {
    let found = run_in_mirror(
        mirror,
        ["config", "--get", MIRROR_ORIGIN_KEY],
        "config",
        LOCAL_DEADLINE,
    )?;
    // git exits with 1 for a key that the config lacks.
    if found.status.code() == Some(1) {
        return Ok(None);
    }
    let url = trimmed(&found.ok("config", mirror)?);
    Ok((!url.is_empty()).then_some(url))
}

/// Records `url`, without a password, as the address that a later fetch of the
/// short form uses. Only an address that the person chose comes here.
pub(super) fn record(mirror: &Path, url: &GitRemote) -> Result<(), Error> {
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

/// Reports whether `mirror` records an address that [`RepoUrl::parse`]
/// refuses. Its branches and tags can then be those of another repository
/// than the one that the mirror's path names.
pub(super) fn records_a_refused_address(mirror: &Path) -> Result<bool, Error> {
    Ok(recorded(mirror)?.is_some_and(|address| RepoUrl::parse(&address).is_err()))
}

/// Fails once for a mirror that [`records_a_refused_address`], so that the
/// person hears of it before `url` is fetched into it. It removes the record
/// first, so the next run fetches, which replaces every branch and tag of
/// the mirror. The objects stay, because clones can borrow them.
pub(super) fn forget_refused_address(mirror: &Path, url: &GitRemote) -> Result<(), Error> {
    if !records_a_refused_address(mirror)? {
        return Ok(());
    }
    run_in_mirror(
        mirror,
        ["config", "--unset-all", MIRROR_ORIGIN_KEY],
        "config",
        LOCAL_DEADLINE,
    )?
    .ok("config", mirror)?;
    Err(Error::MirrorFetchFailed {
        origin: Box::new(url.url().clone()),
        mirror: mirror.to_path_buf(),
        message: "The mirror was last fetched from an address mxv does not accept. mxv removed that address from its record. On the next run, mxv replaces the mirror's branches and tags with the origin's.".to_owned(),
        record_removed: true,
    })
}

/// Sets the time of the last fetch of `mirror` to now, by putting an empty
/// `FETCH_HEAD` in place of one where git wrote a part of the URL.
pub(super) fn mark_fetched(mirror: &Path) -> Result<(), Error> {
    store::replace_file(&mirror.join("FETCH_HEAD"), b"")
}

/// Returns the failure of a fetch or a read of `url` for `mirror`.
pub(super) fn fetch_failure(failed: &Failed, url: &GitRemote, mirror: &Path) -> Error {
    failed.about(Some(url.url()), |message| Error::MirrorFetchFailed {
        origin: Box::new(url.url().clone()),
        mirror: mirror.to_path_buf(),
        message,
        record_removed: false,
    })
}
