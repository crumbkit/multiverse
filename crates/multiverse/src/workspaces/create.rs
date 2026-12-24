//! The steps that a new workspace of worktrees and one of clones share:
//! taking the name, and making the directory.

use std::fs;
use std::ops::ControlFlow;
use std::path::Path;

use crate::backend::Backend;
use crate::error::Error;
use crate::record::Workspace;
use crate::store::Created;
use crate::workspaces::{MadeSoFar, Mode, NewOutcome, Workspaces};

impl<B: Backend> Workspaces<B> {
    /// Takes the name of `workspace` by writing its record, and returns the
    /// workspace for the caller to make. It breaks with the outcome of the
    /// creation instead on a dry run, which writes nothing, and when a
    /// record has held the name since the caller looked.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Store::create`](crate::Store::create) and
    /// [`Store::read`](crate::Store::read).
    pub(super) fn claim(
        &self,
        mut workspace: Workspace,
        mode: Mode,
    ) -> Result<ControlFlow<NewOutcome, Workspace>, Error> {
        if mode == Mode::DryRun {
            return Ok(ControlFlow::Break(NewOutcome::Planned(workspace)));
        }
        if self.store.create(&mut workspace)? == Created::Taken {
            let holder = self.store.read(&workspace.name)?;
            return Ok(ControlFlow::Break(holder.map_or(
                NewOutcome::PathTaken(workspace.path),
                NewOutcome::NameTaken,
            )));
        }
        Ok(ControlFlow::Continue(workspace))
    }
}

/// Makes the directory of `workspace`, which must not exist yet, below
/// `root`, which it also makes when it is missing, and notes the
/// workspace's directory in `made`.
///
/// # Errors
///
/// Returns [`Error::Unwritable`] for the directory that it cannot make.
pub(super) fn make_root(
    root: &Path,
    workspace: &Workspace,
    made: &mut MadeSoFar,
) -> Result<(), Error> {
    let unwritable = |path: &Path| {
        let path = path.to_path_buf();
        move |source| Error::Unwritable { path, source }
    };
    fs::create_dir_all(root).map_err(unwritable(root))?;
    fs::create_dir(&workspace.path).map_err(unwritable(&workspace.path))?;
    made.directory = true;
    Ok(())
}
