//! The `mxv add` that a refused run was, for the steps that run it, or a
//! part of it, again. A step that dropped the caller's workspace or a flag
//! would act on another workspace, or do more than the caller asked.

use std::path::{Path, PathBuf};

use crumbkit::{Call, Recovery, Then};
use multiverse::{Backend as _, Checkout, Error, Git, RepoOrigin, Workspace};

use super::MxvFailure;
use crate::cli::{AddArgs, StartArg};

/// The clap id of `--dry-run`, which `crumbkit::DryRun` gives it.
pub(crate) const DRY_RUN: &str = "crumbkit_dry_run";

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
    /// The value of `--branch` or `--pr`.
    start: Option<StartArg>,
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
            start: args.start(),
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

    /// Returns the call that the caller made with `start` in place of its
    /// `--branch` or `--pr`.
    pub(crate) fn starting_on(self, start: Option<StartArg>) -> Self {
        Self { start, ..self }
    }

    /// Returns the call that the caller made with the repository `repo`, or
    /// with one that the step leaves to the caller.
    pub(crate) fn with_repo(self, repo: Option<PathBuf>) -> Self {
        Self { repo, ..self }
    }

    /// Returns the call that adds a repository in a folder that the caller
    /// chooses, with the other flags that the caller gave. `repo` is the
    /// repository's short form, or `None` when the caller gives it.
    pub(crate) fn in_another_folder(&self, repo: Option<&str>) -> Call {
        let call = add_to(&self.workspace);
        let call = match repo {
            Some(repo) => call.value("repo", repo),
            None => call.arg("repo"),
        }
        .arg("folder");
        self.flags(match &self.manifest {
            Some(file) => path_value(call, "manifest", file),
            None => call,
        })
    }

    /// Returns the step that adds a repository by the address that the caller
    /// uses for it, with the other flags that the caller gave. It is no dry
    /// run, because a dry run records no address.
    pub(crate) fn with_own_address(&self) -> Recovery {
        let run = Self {
            dry_run: false,
            ..self.clone()
        };
        let call = add_to(&run.workspace).arg("repo");
        own_address(run.flags(match &run.manifest {
            Some(file) => path_value(call, "manifest", file),
            None => call,
        }))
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
        let call = match &self.folder {
            Some(folder) => call.value("folder", folder),
            None => call,
        };
        match &self.start {
            Some(start) => start.on(call),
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

/// What the caller does before an `mxv add` whose `--repo` they give, so mxv
/// records the address that they use.
pub(crate) const OWN_ADDRESS: &str =
    "add it once with the URL that you use for it, and mxv remembers that address";

/// Returns the step that runs `add` with the address that the caller uses, as
/// [`OWN_ADDRESS`] says.
pub(crate) fn own_address(add: Call) -> Recovery {
    Recovery::after(OWN_ADDRESS, Then::Run(add))
}

/// Returns `mxv add --workspace` with the name `workspace`.
fn add_to(workspace: &str) -> Call {
    Call::new(&["add"]).value("workspace", workspace)
}

/// Returns `call` with `path` as the value of the argument `id`, or with
/// the argument's placeholder when `path` is not UTF-8, because no call
/// holds such a path as the caller typed it.
pub(crate) fn path_value(call: Call, id: &'static str, path: &Path) -> Call {
    match path.to_str() {
        Some(path) => call.value(id, path),
        None => call.arg(id),
    }
}

/// The `mxv add` that resumes an unfinished checkout, and what it needs
/// first.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Resume {
    /// The value of `--repo`, or `None` when mxv does not know the origin,
    /// so the caller gives it.
    pub(crate) repo: Option<PathBuf>,
    /// The branch that the record gives the checkout, when it is not the
    /// workspace's name. The record holds no more about a `--branch` or
    /// `--pr` of the stopped `mxv add`.
    pub(crate) branch: Option<String>,
    /// The person's repository when it is not at `repo` any more.
    pub(crate) gone: Option<PathBuf>,
    /// The workspace manifest and the folder of the one other checkout,
    /// when the call needs `--manifest`.
    pub(crate) manifest: Option<(PathBuf, String)>,
}

impl Resume {
    /// Returns what resumes the unfinished checkout of `workspace`, whose
    /// mirror lies below `mirrors`. The record holds neither the
    /// `--manifest` nor the `--no-clone` of the stopped `mxv add`, so the
    /// call has a `--manifest` only when mxv refuses the call without one.
    fn of(workspace: &Workspace, checkout: &Checkout, mirrors: Option<&Path>) -> Self {
        let source = checkout.working_source();
        Self {
            repo: source.map_or_else(
                || recorded_origin(&checkout.source, mirrors?),
                |source| Some(source.to_path_buf()),
            ),
            branch: Some(&checkout.branch)
                .filter(|branch| branch.as_str() != workspace.name.as_str())
                .cloned(),
            gone: source
                .filter(|source| {
                    matches!(
                        Git.repository(source),
                        Err(Error::RepositoryNotFound { .. })
                    )
                })
                .map(Path::to_path_buf),
            manifest: workspace
                .resume_needs_manifest()
                .map(|other| (workspace.manifest_file(), other.name)),
        }
    }

    /// Returns the call that resumes the checkout in the folder `folder` of
    /// the workspace `workspace`.
    /// `branch` is its `--branch`, if it has one.
    pub(super) fn call(&self, workspace: &str, folder: &str, branch: Option<&str>) -> Call {
        let call = add_to(workspace);
        let call = match &self.repo {
            Some(repo) => path_value(call, "repo", repo),
            None => call.arg("repo"),
        }
        .value("folder", folder);
        let call = match branch {
            Some(branch) => call.value("branch", branch),
            None => call,
        };
        match self.manifest {
            Some(_) => call.arg("manifest"),
            None => call,
        }
    }
}

/// Returns the failure of a command that needs every checkout of
/// `workspace`, or `None` when no `mxv add` left one unfinished. `mirrors`
/// is the directory of the mirrors.
pub(crate) fn unfinished(workspace: &Workspace, mirrors: Option<&Path>) -> Option<MxvFailure> {
    let checkout = workspace.unfinished_checkout()?;
    Some(MxvFailure::Incomplete {
        name: workspace.name.to_string(),
        folder: checkout.name.clone(),
        repository: checkout.source.clone(),
        resume: Box::new(Resume::of(workspace, checkout, mirrors)),
    })
}

/// Returns the origin of `mirror`, a mirror below `mirrors`, as a `--repo`
/// names it: the URL that the mirror records, which holds no password, or the
/// short form that the mirror's path gives when it records none. mxv takes no
/// mirror's directory as `--repo`, because a mirror has no working tree. It
/// returns `None` for a URL or a path that `--repo` refuses, or whose own
/// mirror is another, and for a mirror that is gone, because mxv then does not
/// know how the person reaches the origin.
fn recorded_origin(mirror: &Path, mirrors: &Path) -> Option<PathBuf> {
    let named = match Git.mirror_origin(mirror).ok()? {
        Some(recorded) => recorded,
        None if mirror.join("HEAD").is_file() => RepoOrigin::short_form_of_mirror(mirror, mirrors)?,
        None => return None,
    };
    let origin = RepoOrigin::parse(&named).ok()?;
    (origin.mirror_in(mirrors) == mirror).then(|| PathBuf::from(origin.to_string()))
}
