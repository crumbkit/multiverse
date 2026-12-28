//! Builds the [`SandboxSpec`] of one process from its app's permissions,
//! and creates the app's own directories.
//!
//! The engine calls it before the process starts. `launch.rs` later applies
//! the spec in the launcher, and `capabilities.rs` turns the spec into the
//! rules that nono enforces, so this module applies nothing.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use super::linked::check_links;
use super::path_entry::PathJudge;
use super::protected::{HOME_METADATA, Protected, always_protected};
use super::system_paths::{
    DEVELOPER_BUNDLES, DEVELOPER_DIR_LINK, DEVELOPER_TOOLS, SYSTEM_DENY, add_toolchain,
    developer_dir, homebrew_deny, homebrew_prefix, system_read, toolchain,
};
use super::verify::{check, create_dir_nofollow, is_profile_path, shared_ancestor};
use super::{Launcher, SandboxError, SandboxSpec, canonical, program};
use crate::name::{AppName, WorkspaceId};
use crate::plan::{AppPlan, Permissions, ProcessPlan, STATE};
use crate::source::Source;

/// The paths of one workspace that the host program gives the plan: the
/// workspace's own directory, which holds every checkout, and the paths of
/// the workspace that a sandboxed app may never read or write, such as its
/// manifest. They are not part of the plan's digest.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct WorkspacePaths {
    /// The workspace's own directory, or `None` when the host program gave
    /// none, and phase takes the parent of each checkout instead.
    pub(crate) dir: Option<PathBuf>,
    /// The workspace's protected paths.
    pub(crate) protected: Vec<PathBuf>,
}

/// What the engine knows when it builds a process's sandbox, besides the
/// plan.
#[derive(Clone, Debug)]
pub(crate) struct Context<'a> {
    /// phase's state directory.
    pub(crate) state_dir: &'a Path,
    /// The workspace's stable id.
    pub(crate) workspace: &'a WorkspaceId,
    /// The workspace's own directory and protected paths.
    pub(crate) workspace_paths: &'a WorkspacePaths,
    /// The value of `PATH` that keepers and apps inherit, or `None`.
    pub(crate) path: Option<&'a str>,
    /// The value of `HOME` that keepers and apps inherit, or `None`.
    pub(crate) home: Option<&'a Path>,
    /// The paths that the host program protects, such as its own state and
    /// data directories.
    pub(crate) protected: &'a [PathBuf],
    /// The paths that the sandboxed apps of the plan may write.
    pub(crate) writes: &'a BTreeSet<PathBuf>,
    /// The loopback ports that the apps of the app's `connect` serve.
    pub(crate) connect: BTreeSet<u16>,
    /// The program that runs the launcher.
    pub(crate) launcher: Launcher,
}

/// The directories that an app may always write, under phase's state
/// directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AppDirs {
    /// The directory that holds both, `apps/<workspace>/<app>`.
    pub(crate) base: PathBuf,
    /// The app's state directory, which `$STATE` names.
    pub(crate) state: PathBuf,
    /// The app's temporary directory.
    pub(crate) tmp: PathBuf,
}

impl AppDirs {
    /// Returns the directories of `app` in `workspace` under `state_dir`:
    /// `apps/<workspace>/<app>/state` and `.../tmp`. `state_dir` is
    /// resolved, and no name below it is, so [`AppDirs::create`] and the
    /// launcher refuse a symbolic link at any of those names.
    pub(crate) fn of(state_dir: &Path, workspace: &WorkspaceId, app: &AppName) -> Self {
        let base = canonical(state_dir)
            .join("apps")
            .join(workspace.to_string())
            .join(app.as_str());
        Self {
            state: base.join("state"),
            tmp: base.join("tmp"),
            base,
        }
    }

    /// Creates both directories and sets them readable only by the user,
    /// also when they exist already. It refuses a directory when any name
    /// of its path is a symbolic link, and never changes the mode of a
    /// link's target.
    pub(crate) fn create(&self) -> Result<(), SandboxError> {
        for dir in [&self.state, &self.tmp] {
            let unusable = |error: std::io::Error| SandboxError::Unusable {
                path: dir.clone(),
                reason: error.to_string(),
            };
            let opened = create_dir_nofollow(dir).map_err(unusable)?;
            rustix::fs::fchmod(&opened, rustix::fs::Mode::from_raw_mode(0o700))
                .map_err(|errno| unusable(errno.into()))?;
        }
        Ok(())
    }
}

/// Returns the sandbox of `process` of the host `app`, whose permissions
/// are `permissions`, after creating the app's own directories.
///
/// # Errors
///
/// Returns a [`SandboxError`] when the app runs from a release or from the
/// workspace's own directory, an allowed path reaches a protected one, a
/// writable path reaches one the app may only read, a symbolic link below
/// the checkout leads a writable path elsewhere, a path cannot be used or
/// held, or the launcher cannot be named.
pub(crate) fn spec(
    app: &AppPlan,
    process: &ProcessPlan,
    permissions: &Permissions,
    context: &Context<'_>,
) -> Result<SandboxSpec, SandboxError> {
    let (dirs, spec) = unmade(app, process, permissions, context)?;
    dirs.create()?;
    Ok(spec)
}

/// Returns `path` and the path that it resolves to, which differ when a
/// symbolic link lies on it. The sandbox then covers the link's own name as
/// well as its target.
fn name_and_target(path: PathBuf) -> [PathBuf; 2] {
    let target = canonical(&path);
    [path, target]
}

/// Returns the paths that the sandbox of an app always denies: those of
/// every sandbox, phase's state directory, the paths that the host program
/// and the workspace protect, and the workspace's own directory
/// `workspace_dir` apart from the app's `checkout`. All but the first and
/// the last leave out `own`, the app's own directories, and the paths that
/// the host program protects also leave out `folder`, the folder of a
/// server that the host program itself plans.
fn protected_paths(
    context: &Context<'_>,
    checkout: &Path,
    workspace_dir: Option<&Path>,
    own: &[&Path],
    folder: Option<&Path>,
) -> Vec<Protected> {
    let mut protected = always_protected(context.home);
    protected.push(Protected::except(context.state_dir, own));
    // The host program may protect a directory that holds phase's state,
    // as mxv protects its state directory, so its protection also leaves
    // out the app's own directories.
    let own_or_folder: Vec<&Path> = own.iter().copied().chain(folder).collect();
    let of_host = context.protected.iter();
    protected.extend(of_host.map(|path| Protected::except(path, &own_or_folder)));
    let of_workspace = context.workspace_paths.protected.iter();
    protected.extend(of_workspace.map(|path| Protected::except(path, own)));
    if let Some(workspace) = workspace_dir {
        protected.push(Protected::except(workspace, &[checkout]));
    }
    protected
}

/// Returns the folder of `app`, whose source is `dir`, when the app is a
/// server that the host program itself plans, and `None` for any other app.
/// The folder's own name is not resolved, so a symbolic link in its place
/// makes no exception for the link's target.
fn own_server_folder(app: &AppPlan, dir: &Path) -> Option<PathBuf> {
    app.own_server?;
    Some(canonical(dir.parent()?).join(dir.file_name()?))
}

/// Returns the paths that every app may read: the system's directories, and
/// the developer directory unless it reaches one of `protected`.
fn always_read(home: Option<&Path>, protected: &[Protected]) -> BTreeSet<PathBuf> {
    let bundles: Vec<PathBuf> = std::iter::once(PathBuf::from(DEVELOPER_BUNDLES))
        .chain(home.map(|home| home.join("Applications")))
        .collect();
    let tools = [PathBuf::from(DEVELOPER_TOOLS)];
    let developer = developer_dir(Path::new(DEVELOPER_DIR_LINK), &bundles, &tools)
        .filter(|dir| !protected.iter().any(|found| found.reached_by(dir)));
    system_read()
        .iter()
        .filter(|path| path.exists())
        .map(|path| canonical(path))
        .chain(developer)
        .collect()
}

/// Returns the sandbox as [`spec`] does, with the app's own directories,
/// which it does not create.
///
/// # Errors
///
/// Returns the errors of [`spec`] other than those of [`AppDirs::create`].
pub(super) fn unmade(
    app: &AppPlan,
    process: &ProcessPlan,
    permissions: &Permissions,
    context: &Context<'_>,
) -> Result<(AppDirs, SandboxSpec), SandboxError> {
    let Source::Checkout { dir, .. } = &app.source else {
        return Err(SandboxError::Release);
    };
    let checkout = canonical(dir);
    let workspace_dir = context
        .workspace_paths
        .dir
        .as_deref()
        .map(canonical)
        .or_else(|| checkout.parent().map(Path::to_path_buf));
    if workspace_dir.as_ref() == Some(&checkout) {
        return Err(SandboxError::WorkspaceRoot(checkout));
    }
    let dirs = AppDirs::of(context.state_dir, context.workspace, &app.name);
    // The app's own state and tmp directories lie inside phase's state
    // directory, which is protected apart from them. The spec names both as
    // they stand below that resolved directory and never resolves either
    // one, so it grants the target of no link in their place.
    // `AppDirs::create` and the launcher refuse such a link.
    let own: [&Path; 2] = [&dirs.state, &dirs.tmp];
    let folder = own_server_folder(app, dir);
    let protected = protected_paths(
        context,
        &checkout,
        workspace_dir.as_deref(),
        &own,
        folder.as_deref(),
    );
    let mut write: BTreeSet<PathBuf> = [dirs.state.clone(), dirs.tmp.clone()].into();
    // Each entry apart from `$STATE`, with the path that the spec grants for
    // it, which `check_links` judges below.
    let named: Vec<(&String, PathBuf)> = permissions
        .write
        .iter()
        .filter(|entry| *entry != STATE)
        .map(|entry| (entry, canonical(&checkout.join(entry))))
        .collect();
    write.extend(named.iter().map(|(_, path)| path.clone()));
    let mut read = always_read(context.home, &protected);
    read.insert(checkout.clone());
    let mut read_only: BTreeSet<PathBuf> = BTreeSet::new();
    for program in program::link_chain(&context.launcher.program) {
        if let Some(parent) = program.parent() {
            read_only.insert(canonical(parent));
        }
        read_only.insert(canonical(&program));
    }
    read_only.extend(name_and_target(checkout.join(".git")));
    let mut path_dirs = Vec::new();
    let mut metadata: BTreeSet<PathBuf> = BTreeSet::new();
    if let Some(home) = context.home {
        for name in HOME_METADATA {
            metadata.insert(canonical(home).join(name));
            metadata.insert(canonical(&home.join(name)));
        }
    }
    let mut deny: BTreeSet<PathBuf> = BTreeSet::new();
    let writes: BTreeSet<PathBuf> = write.union(context.writes).cloned().collect();
    let judge = PathJudge {
        writes: &writes,
        checkout: &checkout,
        protected: &protected,
    };
    for entry in context.path.unwrap_or_default().split(':') {
        let entry = Path::new(entry);
        if !entry.is_absolute() {
            continue;
        }
        if let Some(prefix) = homebrew_prefix(entry) {
            deny.extend(homebrew_deny(prefix).iter().map(|path| canonical(path)));
        }
        read_only.insert(canonical(entry));
        // A `PATH` entry that reaches a protected path, such as the home
        // directory, or that leads through a link inside a path that an app
        // of the plan may write, lets the app look nothing up in it and read
        // nothing.
        if let Some(place) = judge.looked_up(entry) {
            // The checkout's read already allows the lookup in a covered
            // folder that the entry names without a link.
            if entry != place || !judge.is_covered(&place) {
                path_dirs.push(entry.to_path_buf());
            }
            if place.exists() {
                read_only.insert(place);
            }
        }
        add_toolchain(
            &mut read,
            &mut read_only,
            &mut metadata,
            &toolchain(entry, context.home),
            &judge,
        );
    }
    deny.extend(protected.iter().map(|found| found.path.clone()));
    deny.extend(
        SYSTEM_DENY
            .iter()
            .flat_map(|path| name_and_target(PathBuf::from(path))),
    );
    let listen = permissions
        .listen
        .iter()
        .filter_map(|port| app.ports.get(port))
        .map(|port| port.get())
        .collect();
    let mut spec = SandboxSpec {
        read,
        write,
        path_dirs,
        protected,
        read_only,
        deny,
        metadata,
        listen,
        connect: context.connect.clone(),
        graalvm_signals: app.own_server.is_some_and(|server| server.graalvm_signals),
        tmp: dirs.tmp.clone(),
        launcher: context.launcher.clone(),
        program: None,
    };
    // The keeper's own program is judged against the finished spec, as an
    // `exec`'s is, so a link the app may write cannot choose the file.
    program::grant_keeper_program(&mut spec, &process.run, &writes)?;
    check(&spec)?;
    for path in &spec.write {
        if let Some(dir) = shared_ancestor(path) {
            return Err(SandboxError::SharedDirectory {
                path: path.clone(),
                dir,
            });
        }
    }
    if let Some(path) = spec
        .write
        .iter()
        .find(|path| !path.starts_with(&checkout) && !own.contains(&path.as_path()))
    {
        return Err(SandboxError::OutsideCheckout {
            path: path.clone(),
            checkout: checkout.clone(),
        });
    }
    for path in spec
        .read
        .iter()
        .chain(&spec.write)
        .chain(&spec.deny)
        .chain(&spec.read_only)
        .chain(&spec.path_dirs)
        .chain(&spec.metadata)
    {
        if !is_profile_path(path) {
            return Err(SandboxError::Unwritable(path.clone()));
        }
    }
    for (entry, path) in &named {
        check_links(&checkout, entry, path)?;
    }
    Ok((dirs, spec))
}
