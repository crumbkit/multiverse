//! The `mxv add` that a refused run was, for the steps that run it, or a
//! part of it, again. A step that dropped the caller's workspace or a flag
//! would act on another workspace, or do more than the caller asked.

use std::path::{Path, PathBuf};

use crumbkit::Call;

use super::MxvFailure;
use crate::cli::AddArgs;

/// The clap id of `--dry-run`, which `crumbkit::DryRun` gives it.
const DRY_RUN: &str = "crumbkit_dry_run";

/// What the caller gave to `mxv add`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Given {
    /// The workspace's name, which every step names, because the caller may
    /// stand outside the workspace.
    workspace: String,
    /// The value of `--repo`.
    repo: Option<PathBuf>,
    /// The value of `--as`.
    folder: Option<String>,
    /// Whether the caller gave `--needed` in place of `--repo`.
    needed: bool,
    /// The value of `--manifest`.
    manifest: Option<PathBuf>,
    /// Whether the caller gave `--no-clone`.
    no_clone: bool,
    /// Whether the caller gave `--dry-run`.
    dry_run: bool,
}

impl Given {
    /// Returns what `args` gave for the workspace `workspace`, in a run
    /// that is a dry run when `dry_run` is true.
    pub(crate) fn new(args: &AddArgs, workspace: &str, dry_run: bool) -> Self {
        Self {
            workspace: workspace.to_owned(),
            repo: args.repo.clone(),
            folder: args.folder.clone(),
            needed: args.needed,
            manifest: args.manifest.clone(),
            no_clone: args.no_clone,
            dry_run,
        }
    }

    /// Returns the refusal of the call while the workspace, whose one
    /// checkout is in `folder`, has the workspace manifest `manifest`.
    pub(crate) fn needs_manifest(self, manifest: PathBuf, folder: String) -> MxvFailure {
        MxvFailure::ManifestNeeded {
            name: self.workspace.clone(),
            manifest,
            folder,
            given: Box::new(self),
        }
    }

    /// Returns the call that the caller made.
    pub(crate) fn again(&self) -> Call {
        let call = self.target();
        self.flags(match &self.manifest {
            Some(file) => path_value(call, "manifest", file),
            None => call,
        })
    }

    /// Returns the call that the caller made with a `--manifest` whose file
    /// the caller still writes.
    pub(crate) fn with_manifest(&self) -> Call {
        self.flags(self.target().arg("manifest"))
    }

    /// Returns the call that adds the repository `origin` in a folder that
    /// the caller chooses, with the other flags that the caller gave.
    pub(crate) fn in_another_folder(&self, origin: &str) -> Call {
        let call = add_to(&self.workspace).value("repo", origin).arg("folder");
        self.flags(match &self.manifest {
            Some(file) => path_value(call, "manifest", file),
            None => call,
        })
    }

    /// Returns the call with the workspace and what the caller adds to it.
    fn target(&self) -> Call {
        let call = add_to(&self.workspace);
        if self.needed {
            return call.flag("needed");
        }
        let call = match &self.repo {
            Some(repo) => path_value(call, "repo", repo),
            None => call.arg("repo"),
        };
        match &self.folder {
            Some(folder) => call.value("folder", folder),
            None => call,
        }
    }

    /// Returns `call` with each flag without a value that the caller gave.
    fn flags(&self, call: Call) -> Call {
        let call = if self.no_clone {
            call.flag("no_clone")
        } else {
            call
        };
        if self.dry_run {
            call.flag(DRY_RUN)
        } else {
            call
        }
    }
}

/// Returns `mxv add --workspace` with the name `workspace`.
fn add_to(workspace: &str) -> Call {
    Call::new(&["add"]).value("workspace", workspace)
}

/// Returns `call` with `path` as the value of the argument `id`, or with
/// the argument's placeholder when `path` is not UTF-8, because no call
/// holds such a path as the caller typed it.
fn path_value(call: Call, id: &'static str, path: &Path) -> Call {
    match path.to_str() {
        Some(path) => call.value(id, path),
        None => call.arg(id),
    }
}

/// Returns the call that resumes the unfinished checkout of `repository` in
/// the folder `folder` of the workspace `workspace`.
pub(super) fn resume(workspace: &str, repository: &Path, folder: &str) -> Call {
    path_value(add_to(workspace), "repo", repository).value("folder", folder)
}
