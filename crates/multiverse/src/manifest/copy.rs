//! The text of a workspace manifest that mxv copies, with the permission bits
//! of the file that it read the text from.

use std::fs::Metadata;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;

use crate::error::Error;
use crate::store;

/// The text of a workspace manifest to write, and the permission bits that
/// its file gets.
///
/// One that mxv read from a regular file, with [`Manifest::read_named`] or
/// as a [`Template`], carries the read, write and execute bits of that file
/// for its owner, its group and others, and its owner can always read and
/// write the copy. One made from text alone, or read from anything else,
/// such as a pipe, gets the bits that the umask gives a new file.
///
/// [`Manifest::read_named`]: crate::Manifest::read_named
/// [`Template`]: crate::Template
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManifestCopy {
    /// The text.
    text: String,
    /// The permission bits of the copy, or `None` for those of the umask.
    mode: Option<u32>,
}

impl ManifestCopy {
    /// Returns `text`, which mxv read from an open file with `metadata`.
    pub(crate) fn read_from(text: String, metadata: &Metadata) -> Self {
        let mode = metadata
            .is_file()
            .then(|| metadata.permissions().mode() & 0o777 | 0o600);
        Self { text, mode }
    }

    /// Returns the copy with `text` in place of its own, and the same
    /// permission bits.
    pub(crate) fn with_text(self, text: String) -> Self {
        Self { text, ..self }
    }

    /// Returns the text.
    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Writes the manifest to `path` in one step.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Unwritable`] when a step of the write fails.
    pub(crate) fn write(&self, path: &Path) -> Result<(), Error> {
        match self.mode {
            Some(mode) => store::replace_file_as(path, self.text.as_bytes(), mode),
            None => store::replace_file(path, self.text.as_bytes()),
        }
    }
}

/// The manifest `text`, whose file gets the bits of the umask.
impl From<&str> for ManifestCopy {
    fn from(text: &str) -> Self {
        Self {
            text: text.to_owned(),
            mode: None,
        }
    }
}
