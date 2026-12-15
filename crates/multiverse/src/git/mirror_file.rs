//! Reads one file of a branch of a bare mirror, which `mxv add --needed`
//! uses to read a provider's `mxv.toml` and starmap files before the
//! workspace has a checkout of it.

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
        let object = format!("refs/heads/{branch}:{path}");
        let kind = run_in_mirror(
            mirror,
            ["cat-file", "-t", object.as_str()],
            "cat-file",
            LOCAL_DEADLINE,
        )?;
        if !kind.status.success() || kind.stdout.trim() != "blob" {
            return Ok(None);
        }
        let text = run_in_mirror(
            mirror,
            ["cat-file", "blob", object.as_str()],
            "cat-file",
            LOCAL_DEADLINE,
        )?
        .ok("cat-file", mirror)?;
        Ok(Some(text))
    }
}
