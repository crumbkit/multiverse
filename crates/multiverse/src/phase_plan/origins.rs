//! The checkouts of a workspace as a plan sees them, which a bind that
//! names a need matches against the need's repository.

use std::path::{Path, PathBuf};

use crate::record::Workspace;

/// A checkout of a workspace as a plan sees it: its folder and the key of
/// the bare mirror of its origin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CheckoutOrigin {
    /// The checkout's folder in the workspace.
    pub(crate) folder: String,
    /// The mirror that the clone borrows from.
    pub(crate) mirror: CheckoutMirror,
}

/// The mirror of a checkout, as a need's repository is matched against it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum CheckoutMirror {
    /// The checkout is a worktree with no mirror, which only an old
    /// workspace holds.
    Worktree,
    /// The clone borrows from the mirror whose path below the mirror
    /// directory is this key, such as `github.com/acme/app.git`.
    Key(PathBuf),
    /// The clone borrows from a mirror outside the mirror directory, or
    /// the plan does not know the mirror directory, so its key is not
    /// known.
    Elsewhere,
}

/// Returns each checkout of `workspace` with the key of its mirror below
/// `mirrors`, the mirror directory, from the workspace's record.
pub(crate) fn origins(workspace: &Workspace, mirrors: Option<&Path>) -> Vec<CheckoutOrigin> {
    workspace
        .checkouts
        .iter()
        .map(|checkout| CheckoutOrigin {
            folder: checkout.path.file_name().map_or_else(
                || checkout.name.clone(),
                |folder| folder.to_string_lossy().into_owned(),
            ),
            mirror: match checkout.mirror() {
                None => CheckoutMirror::Worktree,
                Some(mirror) => mirrors
                    .and_then(|mirrors| mirror.strip_prefix(mirrors).ok())
                    .map_or(CheckoutMirror::Elsewhere, |key| {
                        CheckoutMirror::Key(key.to_path_buf())
                    }),
            },
        })
        .collect()
}
