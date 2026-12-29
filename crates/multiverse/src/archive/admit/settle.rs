//! Deciding what an archive does with browser-test output and with the paths
//! that only a repository's `mxv.toml` declares disposable, after the
//! classification that a removal shares.

use super::ArchiveOptions;
use super::ignored_files::of_folder;
use crate::backend::Backend;
use crate::disk::{DisposablePath, keep_reason};
use crate::disposable::DisposableSet;
use crate::error::Error;
use crate::record::Workspace;
use crate::workspaces::{Fate, Removal, Workspaces};

/// What an archive does with the directories of
/// [`TEST_OUTPUT`](crate::TEST_OUTPUT).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TestOutput {
    /// Their names mean nothing: the archive keeps each one that no glob
    /// makes disposable, and treats a declared one as any other declared
    /// path.
    #[default]
    AsDeclared,
    /// The archive deletes each one that git ignores as a whole and that
    /// holds no tracked file and no repository, declared or not, as it
    /// deletes build output.
    Delete,
}

/// What an archive does with a path that only a repository's own `mxv.toml`
/// declares disposable.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DeclaredPaths {
    /// The archive deletes it. The caller names it in a question, or lists it
    /// as lost with `force`. `mxv archive` asks nothing about a directory that
    /// [`DisposableSet::test_output`] matches, and names it in its result.
    #[default]
    Delete,
    /// The archive keeps it with the ignored files, and a restore writes it
    /// back.
    Keep,
}

/// Changes `removal`, the classification that `mxv remove` and an archive
/// share, into what an archive with `options` does. The removal's lists of
/// each checkout that still stands change together, so the plan, the compare
/// after the move and the result name the same paths.
pub(super) fn settle(removal: &mut Removal, options: ArchiveOptions) {
    let output = DisposableSet::test_output();
    for planned in &mut removal.checkouts {
        if planned.directory != Fate::Removed {
            continue;
        }
        let folder = planned.checkout.name.as_str();
        let own = |listed: &[String]| -> Vec<String> {
            of_folder(listed, folder).map(str::to_owned).collect()
        };
        let named = |path: &str| format!("{folder}: {path}");
        if options.test_output == TestOutput::Delete {
            for path in own(&removal.ignored) {
                // A folder that holds a repository or a mount stays among the
                // ignored paths, where the archive refuses it.
                if output.matches(&path) && keep_reason(&planned.checkout.path, &path).is_none() {
                    let item = named(&path);
                    removal.ignored.retain(|listed| *listed != item);
                    removal.discarded.retain(|listed| *listed != item);
                    removal.disposable.push(item);
                    planned.disposable.push(path);
                }
            }
            for path in own(&removal.manifest) {
                if output.matches(&path) {
                    let item = named(&path);
                    removal.manifest.retain(|listed| *listed != item);
                }
            }
        }
        if options.declared == DeclaredPaths::Keep {
            for path in own(&removal.manifest) {
                let item = named(&path);
                removal.manifest.retain(|listed| *listed != item);
                removal.disposable.retain(|listed| *listed != item);
                planned.disposable.retain(|listed| *listed != path);
                removal.discarded.push(item.clone());
                removal.ignored.push(item);
            }
        }
    }
}

impl<B: Backend> Workspaces<B> {
    /// Returns each disposable directory of `workspace` that the settled
    /// `removal` deletes, with its size.
    pub(super) fn measured(
        &self,
        workspace: &Workspace,
        removal: &Removal,
    ) -> Result<Vec<DisposablePath>, Error> {
        let output = DisposableSet::test_output();
        let mut disposable = self.disk_usage_and(workspace, Some(&output))?.disposable;
        disposable.retain(|found| {
            let item = format!("{}: {}", found.checkout, found.path);
            removal.disposable.contains(&item)
        });
        Ok(disposable)
    }
}
