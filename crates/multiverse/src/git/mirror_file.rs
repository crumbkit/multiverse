//! Reads one file of a branch or a commit of a bare mirror. `mxv add
//! --needed` reads a provider's `mxv.toml` and starmap files with it before the
//! workspace has a checkout of it, and `mxv new --from` the table of the
//! repositories to check out.

use std::path::Path;

use super::{Git, LOCAL_DEADLINE, run_in_mirror};
use crate::error::Error;

impl Git {
    /// Returns the text of the file `path`, relative to the top of the
    /// tree, on the branch `branch` of the bare `mirror`, or `None` when
    /// the branch holds no such file or the file is not text.
    ///
    /// # Errors
    ///
    /// Returns the failure of git when it cannot read the mirror.
    pub fn mirror_file(
        &self,
        mirror: &Path,
        branch: &str,
        path: &str,
    ) -> Result<Option<String>, Error> {
        blob(mirror, &format!("refs/heads/{branch}:{path}"))
    }

    /// Returns the text of the file `path` as [`Git::mirror_file`] does, in
    /// the commit whose full id is `commit`. It returns `None` when `commit`
    /// is not 40 or 64 hex digits, so no other revision reaches git.
    ///
    /// # Errors
    ///
    /// Returns the failure of git when it cannot read the mirror.
    pub fn mirror_file_at(
        &self,
        mirror: &Path,
        commit: &str,
        path: &str,
    ) -> Result<Option<String>, Error> {
        if !matches!(commit.len(), 40 | 64) || !commit.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            return Ok(None);
        }
        blob(mirror, &format!("{commit}:{path}"))
    }
}

/// Returns the text of `object`, which names a file of the bare `mirror`, or
/// `None` when it names no file.
fn blob(mirror: &Path, object: &str) -> Result<Option<String>, Error> {
    let kind = run_in_mirror(
        mirror,
        ["cat-file", "-t", object],
        "cat-file",
        LOCAL_DEADLINE,
    )?;
    if !kind.status.success() || kind.stdout.trim() != "blob" {
        return Ok(None);
    }
    let text = run_in_mirror(
        mirror,
        ["cat-file", "blob", object],
        "cat-file",
        LOCAL_DEADLINE,
    )?
    .ok("cat-file", mirror)?;
    Ok(Some(text))
}
