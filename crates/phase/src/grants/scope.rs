//! The repositories that a grant belongs to, the checkout of an app in
//! them, and the name that a scope gives its grant files.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

/// The most bytes of a scope's label in a grant file's name.
const MOST_LABEL_BYTES: usize = 48;

/// The repositories whose apps share one grant, such as the checkouts of a
/// workspace, named by their source directories and a label that a person
/// recognises in the grant file's name. A scope whose app names come from
/// its checkouts' folders, such as a workspace of several checkouts, also
/// names each checkout's source and the prefix of its app names, so the
/// grant of one folder layout never covers another.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GrantScope {
    /// The label, reduced to letters, digits and hyphens.
    label: String,
    /// The source directories, sorted and without repeats.
    pub(super) paths: Vec<PathBuf>,
    /// Each checkout's source directory and the prefix of its app names,
    /// sorted and without repeats, or none when the app names do not come
    /// from the checkouts' folders.
    pub(super) checkouts: Vec<(PathBuf, String)>,
}

impl GrantScope {
    /// Returns the scope of the repositories at `paths`, in any order, with
    /// `label`, such as the repository's folder name. Every character of
    /// the label other than an ASCII letter, a digit or a hyphen becomes a
    /// hyphen, and a label longer than 48 bytes is cut.
    #[must_use]
    pub fn new(label: &str, paths: impl IntoIterator<Item = PathBuf>) -> Self {
        let mut label: String = label
            .chars()
            .map(|character| {
                if character.is_ascii_alphanumeric() || character == '-' {
                    character
                } else {
                    '-'
                }
            })
            .collect();
        label.truncate(MOST_LABEL_BYTES);
        if label.is_empty() {
            label.push_str("scope");
        }
        let paths: BTreeSet<PathBuf> = paths.into_iter().collect();
        Self {
            label,
            paths: paths.into_iter().collect(),
            checkouts: Vec::new(),
        }
    }

    /// Returns this scope with `checkouts`, in any order: each checkout's
    /// source directory and the prefix that its app names carry, such as
    /// the prefix of its folder. A scope with checkouts names another grant
    /// file than the same scope without them, and an empty list leaves the
    /// scope as it was.
    #[must_use]
    pub fn with_checkouts(
        mut self,
        checkouts: impl IntoIterator<Item = (PathBuf, String)>,
    ) -> Self {
        let checkouts: BTreeSet<(PathBuf, String)> = checkouts.into_iter().collect();
        self.checkouts = checkouts.into_iter().collect();
        self
    }

    /// Returns the label as it appears in the grant file's name.
    #[must_use]
    pub fn label(&self) -> &str {
        &self.label
    }

    /// Returns the source directories, sorted.
    #[must_use]
    pub fn paths(&self) -> &[PathBuf] {
        &self.paths
    }

    /// Returns each checkout's source directory and the prefix of its app
    /// names, sorted, or none for a scope without checkouts.
    #[must_use]
    pub fn checkouts(&self) -> &[(PathBuf, String)] {
        &self.checkouts
    }

    /// Returns the grant file's name without its extension:
    /// `<label>-<16 hex digits of the SHA-256 of the paths>`. Each path is
    /// hashed with a zero byte after it. A scope with checkouts then hashes
    /// one more zero byte and each checkout's source and prefix, each with
    /// a zero byte after it. A scope without checkouts hashes what every
    /// earlier phase hashed, so its file keeps its name. Its paths are
    /// sorted and hold no repeat, so only its first path can be empty, and
    /// its bytes never hold two zero bytes in a row after the first byte,
    /// which the bytes of a scope with checkouts do.
    pub(super) fn stem(&self) -> String {
        let mut hasher = Sha256::new();
        for path in &self.paths {
            hasher.update(path.as_os_str().as_encoded_bytes());
            hasher.update([0]);
        }
        if !self.checkouts.is_empty() {
            hasher.update([0]);
            for (source, prefix) in &self.checkouts {
                hasher.update(source.as_os_str().as_encoded_bytes());
                hasher.update([0]);
                hasher.update(prefix.as_bytes());
                hasher.update([0]);
            }
        }
        let digest = hasher.finalize();
        let mut stem = format!("{}-", self.label);
        for byte in digest.iter().take(8) {
            let _ = write!(stem, "{byte:02x}");
        }
        stem
    }
}

/// The checkout of an app in a scope with checkouts: the source directory
/// of the checkout whose file declares the app, or the workspace's own
/// manifest. A grant file writes it as `{"checkout": "<source>"}` or as
/// `"workspace"`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[non_exhaustive]
pub enum GrantPlace {
    /// The checkout whose source directory is this path.
    Checkout(PathBuf),
    /// The workspace's own manifest.
    Workspace,
}

/// Reports whether an entry whose checkout is `granted` covers a request
/// whose checkout is `requested`. In a scope with checkouts, which
/// `placed` says, it covers the request only when both name the same
/// checkout. In a scope without checkouts the checkouts are not compared.
pub(super) fn same_place(
    placed: bool,
    granted: Option<&GrantPlace>,
    requested: Option<&GrantPlace>,
) -> bool {
    !placed || granted.is_some_and(|granted| Some(granted) == requested)
}
