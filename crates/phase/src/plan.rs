//! The run plan: plain data describing every app, process, source, port,
//! probe, restart policy, dependency and permission of one workspace.
//!
//! multiverse builds the plan from the workspace record and each app's
//! manifest. A plan holds no environment value, so it can be printed,
//! stored and reviewed. [`Plan::new`] is the one way to build a plan, and
//! reading one from JSON goes through it.

use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU16;
use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::name::{AppName, PortName, WorkspaceId, WorkspaceName};
use crate::sandbox::WorkspacePaths;
use crate::source::Source;

mod check;
pub(crate) mod container;
mod own_server;
pub(crate) mod probe;
mod process;
mod process_file;
pub(crate) mod restart;

use check::check_apps;
pub use check::{ContainerProblem, PermissionProblem, PlanError, ProcessProblem, SourceProblem};
pub(crate) use check::{STATE, write_paths};
use container::ContainerOptions;
pub use own_server::OwnServer;
pub use process::{Permissions, ProcessKind, ProcessPlan, SecretDelivery};
pub use process_file::OnceWithoutOneshot;

#[cfg(test)]
mod tests;

/// How long phase waits for a process to become ready, unless the plan
/// states another time.
pub const DEFAULT_READY_TIMEOUT: Duration = Duration::from_secs(60);

/// The longest time a plan may give a process to become ready. A longer
/// time is refused with [`ProcessProblem::ReadyTimeoutOutOfRange`].
pub const MOST_READY_TIMEOUT: Duration = Duration::from_secs(3600);

/// The longest stop grace a plan may give a process. A longer grace is
/// refused with [`ProcessProblem::StopGraceOutOfRange`].
pub const MOST_STOP_GRACE: Duration = Duration::from_secs(3600);

/// Returns [`DEFAULT_READY_TIMEOUT`], for a plan read from JSON that omits
/// it.
const fn default_ready_timeout() -> Duration {
    DEFAULT_READY_TIMEOUT
}

/// The run plan of one workspace. App names are unique within it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "PlanFile", into = "PlanFile")]
pub struct Plan {
    /// The workspace's name.
    workspace: WorkspaceName,
    /// The workspace's stable id, which keys its run record.
    id: WorkspaceId,
    /// The apps, in the order the plan lists them.
    apps: Vec<AppPlan>,
    /// The workspace's own directory and the paths of the workspace that
    /// a sandboxed app may never use, which the host program gives with
    /// [`Plan::with_workspace_dir`]. The plan's JSON form and digest leave
    /// them out.
    workspace_paths: WorkspacePaths,
}

impl Plan {
    /// Returns the plan of the workspace named `workspace`, whose stable id
    /// is `id`, running `apps`.
    ///
    /// # Errors
    ///
    /// Returns a [`PlanError`] when two apps share a name, two processes of
    /// an app share a name, an app depends on an app the plan lacks, an
    /// app's source does not suit its runner, the dependencies form a
    /// cycle, a port is not one of its app's ports, a secret has a value in
    /// the plan, or a process's command, environment, probe or container
    /// fields are unusable, or the processes of an app depend on each other
    /// in a cycle.
    pub fn new(
        workspace: WorkspaceName,
        id: WorkspaceId,
        apps: Vec<AppPlan>,
    ) -> Result<Self, PlanError> {
        check_apps(&apps)?;
        Ok(Self {
            workspace,
            id,
            apps,
            workspace_paths: WorkspacePaths::default(),
        })
    }

    /// Returns this plan with `dir` as the workspace's own directory, which
    /// holds its checkouts, and `protected` as the workspace's paths that a
    /// sandboxed app may never read or write, such as the workspace
    /// manifest. phase refuses to sandbox an app whose checkout is `dir`,
    /// and denies a sandboxed app the rest of `dir` outside its checkout.
    /// Without `dir`, phase takes the parent of each app's checkout as the
    /// workspace's directory.
    #[must_use]
    pub fn with_workspace_dir(mut self, dir: PathBuf, protected: Vec<PathBuf>) -> Self {
        self.workspace_paths = WorkspacePaths {
            dir: Some(dir),
            protected,
        };
        self
    }

    /// Returns the workspace's own directory and protected paths.
    pub(crate) const fn workspace_paths(&self) -> &WorkspacePaths {
        &self.workspace_paths
    }

    /// Returns the workspace's name.
    #[must_use]
    pub const fn workspace(&self) -> &WorkspaceName {
        &self.workspace
    }

    /// Returns the workspace's stable id.
    #[must_use]
    pub const fn id(&self) -> &WorkspaceId {
        &self.id
    }

    /// Returns the apps, in the order the plan lists them.
    #[must_use]
    pub fn apps(&self) -> &[AppPlan] {
        &self.apps
    }

    /// Returns the app named `name`, or `None` when the plan has no such app.
    #[must_use]
    pub fn app(&self, name: &AppName) -> Option<&AppPlan> {
        self.apps.iter().find(|app| &app.name == name)
    }

    /// Returns a 32-byte digest of the plan's JSON form, which the run
    /// record keeps so a later `up` can tell that the plan changed. Equal
    /// plans give equal digests. It is four 64-bit FNV-1a hashes from
    /// different starting values, which detect a change and are not meant
    /// to resist a forged plan.
    pub(crate) fn digest(&self) -> [u8; 32] {
        // A plan always serializes, since its fields are plain data.
        digest(&serde_json::to_vec(self).unwrap_or_default())
    }
}

/// Returns the 32-byte digest of `bytes` that [`Plan::digest`] describes.
pub(crate) fn digest(bytes: &[u8]) -> [u8; 32] {
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    const OFFSETS: [u64; 4] = [
        0xcbf2_9ce4_8422_2325,
        0x8422_2325_cbf2_9ce4,
        0x9ce4_8422_2325_cbf2,
        0x2325_cbf2_9ce4_8422,
    ];
    let mut digest = [0; 32];
    for (lane, offset) in OFFSETS.into_iter().enumerate() {
        let hash = bytes.iter().fold(offset, |hash, byte| {
            (hash ^ u64::from(*byte)).wrapping_mul(PRIME)
        });
        if let Some(slot) = digest.get_mut(lane * 8..lane * 8 + 8) {
            slot.copy_from_slice(&hash.to_be_bytes());
        }
    }
    digest
}

/// The version of the plan's JSON form.
#[derive(Clone, Copy, Serialize, Deserialize)]
enum PlanSchema {
    /// The first version.
    #[serde(rename = "phase/plan/v1")]
    V1,
}

/// The JSON form of a [`Plan`]. A reader refuses any other `schema`.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PlanFile {
    /// The version of the form.
    schema: PlanSchema,
    /// The workspace's name.
    workspace: WorkspaceName,
    /// The workspace's stable id.
    id: WorkspaceId,
    /// The apps.
    apps: Vec<AppPlan>,
}

impl TryFrom<PlanFile> for Plan {
    type Error = PlanError;

    fn try_from(file: PlanFile) -> Result<Self, PlanError> {
        Self::new(file.workspace, file.id, file.apps)
    }
}

impl From<Plan> for PlanFile {
    fn from(plan: Plan) -> Self {
        Self {
            schema: PlanSchema::V1,
            workspace: plan.workspace,
            id: plan.id,
            apps: plan.apps,
        }
    }
}

/// How an app's processes run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RunnerKind {
    /// Each process runs on the machine, under a keeper and the sandbox.
    Host,
    /// The app is one Docker Compose project, and each process is one of
    /// its services.
    Container,
}

/// One app of a plan.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct AppPlan {
    /// The app's name, which is unique within the workspace.
    pub name: AppName,
    /// How the app's processes run.
    pub runner: RunnerKind,
    /// Where the app's program comes from. A host app uses a release or a
    /// checkout, and a container app uses an image.
    pub source: Source,
    /// The app's named ports and the host port that multiverse's ledger
    /// gives each one. phase never allocates a port.
    #[serde(default)]
    pub ports: BTreeMap<PortName, NonZeroU16>,
    /// The app's processes. Process names are unique within the app.
    pub processes: Vec<ProcessPlan>,
    /// The apps that must be ready before this one starts.
    #[serde(default)]
    pub depends: Vec<AppName>,
    /// What the app's processes may do inside the sandbox, or `None` when
    /// the app declares no `[permissions]`. Only a host app that declares
    /// them runs under the sandbox, so `None` runs its processes
    /// unsandboxed. In JSON an app without permissions writes
    /// `"permissions": null`, so the plan's hash, which each process's
    /// run record entry keeps, changes when an app turns the sandbox on or
    /// off.
    #[serde(default)]
    pub permissions: Option<Permissions>,
    /// What the sandbox allows a server that the host program itself plans,
    /// or `None` for every other app. The JSON form and the digests leave it
    /// out when it is `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub own_server: Option<OwnServer>,
    /// The names of the variables that `up --env KEY=VALUE` sets for this
    /// run. Such a value is not a secret, and it reaches the app through
    /// the [`EnvironmentSource`](crate::EnvironmentSource), so the plan
    /// records only its name.
    #[serde(default)]
    pub overrides: BTreeSet<String>,
    /// The bind mounts, cache volumes and run-as user of a container app. A
    /// host app leaves them empty.
    #[serde(default)]
    pub container: ContainerOptions,
}

impl AppPlan {
    /// Returns the plan of an app named `name` that runs with `runner` from
    /// `source`, with no ports, processes, dependencies or permissions.
    #[must_use]
    pub fn new(name: AppName, runner: RunnerKind, source: Source) -> Self {
        Self {
            name,
            runner,
            source,
            ports: BTreeMap::new(),
            processes: Vec::new(),
            depends: Vec::new(),
            permissions: None,
            own_server: None,
            overrides: BTreeSet::new(),
            container: ContainerOptions::default(),
        }
    }

    /// Returns the 32-byte digest of what a run of this app's process
    /// `process` depends on in the plan: the app's runner, source, ports,
    /// permissions and override names, and the process's own plan, which
    /// includes its inputs. The other processes and apps of the plan leave
    /// it unchanged, and so do environment values, which the plan does not
    /// hold, and the names of [`ProcessPlan::compared`]. A oneshot that
    /// declares `once` runs again when its digest changes.
    pub(crate) fn process_digest(&self, process: &ProcessPlan) -> [u8; 32] {
        /// The parts of the plan that the digest covers.
        #[derive(Serialize)]
        struct ProcessPart<'a> {
            /// The app's runner.
            runner: RunnerKind,
            /// The app's source.
            source: &'a Source,
            /// The app's ports.
            ports: &'a BTreeMap<PortName, NonZeroU16>,
            /// The app's permissions.
            permissions: Option<&'a Permissions>,
            /// What the app has as the host program's own server.
            #[serde(skip_serializing_if = "Option::is_none")]
            own_server: Option<OwnServer>,
            /// The names that `up --env` overrides.
            overrides: &'a BTreeSet<String>,
            /// The process.
            process: &'a ProcessPlan,
        }
        let part = ProcessPart {
            runner: self.runner,
            source: &self.source,
            ports: &self.ports,
            permissions: self.permissions.as_ref(),
            own_server: self.own_server,
            overrides: &self.overrides,
            process,
        };
        // The parts are plain data, so they always serialize.
        digest(&serde_json::to_vec(&part).unwrap_or_default())
    }

    /// Reports whether its permissions name `name` as a secret.
    pub(crate) fn is_secret(&self, name: &str) -> bool {
        self.permissions
            .as_ref()
            .is_some_and(|permissions| permissions.secrets.contains(name))
    }
}
