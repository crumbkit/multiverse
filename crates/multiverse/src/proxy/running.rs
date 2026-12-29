//! Caddy's server process, which phase supervises: starts it, gives it a
//! configuration, stops it and names its process id. [`super::process`] runs
//! the short `caddy` commands, such as `caddy version` and `caddy trust`.

use std::fs;
use std::io;
use std::os::unix::net::UnixStream;
use std::time::Duration;

use phase::{
    AppName, AppOutcome, AppPlan, Cancel, Handle, Plan, Probe, ProbeCheck, ProcessName,
    ProcessPlan, Resolve, Restart, RestartLimits, RunnerKind, Selection, Source, UpDeadlines,
    WorkspaceId, WorkspaceName as PhaseWorkspace,
};

use super::environment::NoEnvironment;
use super::{Proxy, ProxyError, Route, admin, caddy_config};
use crate::clock::{self, POLL_INTERVAL, pause};
use crate::error::Error;
use crate::ports;
use crate::printable::in_quotes;
use crate::store;

/// The name of the proxy's one workspace in phase, and its id.
pub(super) const WORKSPACE: &str = "mxv-proxy";

/// How long a start waits for Caddy to answer on its admin socket.
const START_WAIT: Duration = Duration::from_secs(10);

/// How long a stop waits for Caddy to end.
const STOP_WAIT: Duration = Duration::from_secs(15);

/// The longest path of a Unix socket on macOS, with the final NUL, is 104
/// bytes.
pub(super) const MOST_SOCKET_BYTES: usize = 103;

/// Which call started the Caddy that runs after a start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Begun {
    /// This call, which stops Caddy again when the rest of the start fails.
    Now,
    /// An earlier one. Caddy, or phase's keeper that waits to restart it,
    /// ran before this call, and a failure leaves it alone.
    Before,
}

impl Proxy {
    /// Loads `config` and keeps it as the file Caddy starts from.
    pub(super) fn load(&self, config: &serde_json::Value) -> Result<(), ProxyError> {
        let bytes = serde_json::to_vec_pretty(config).map_err(|error| ProxyError::LoadFailed {
            message: error.to_string(),
        })?;
        let response = admin::post(&self.settings.socket(), "/load", &bytes).map_err(|error| {
            ProxyError::LoadFailed {
                message: error.to_string(),
            }
        })?;
        if response.status != 200 {
            return Err(ProxyError::LoadFailed {
                message: in_quotes(String::from_utf8_lossy(&response.body).trim()),
            });
        }
        store::replace_file(&self.settings.bootstrap(), &bytes)?;
        Ok(())
    }

    /// Loads the configuration of `routes`, unless it is `current`, the one
    /// that Caddy runs.
    pub(super) fn load_changed(
        &self,
        routes: &[Route],
        current: Option<&serde_json::Value>,
    ) -> Result<(), ProxyError> {
        let config = caddy_config::render(&self.settings, routes, self.mode().listen());
        if current == Some(&config) {
            return Ok(());
        }
        self.load(&config)
    }

    /// Starts Caddy and makes sure that it runs the configuration of
    /// `routes`. When Caddy does not take it, stops the Caddy that it
    /// started, so a failed start leaves nothing on the listen addresses.
    pub(super) fn start_serving(&self, routes: &[Route]) -> Result<(), ProxyError> {
        let begun = self.start_locked(routes)?;
        self.load_changed(routes, self.current().as_ref())
            .inspect_err(|_| self.stop_failed(begun))
    }

    /// Stops the Caddy that a failed start began itself. The caller reports
    /// why the start failed; when this stop fails too, `mxv proxy check`
    /// finds the Caddy and names `mxv proxy stop`.
    fn stop_failed(&self, begun: Begun) {
        if begun == Begun::Now {
            let _ = self.stop_locked();
        }
    }

    /// Starts Caddy from a file that holds the configuration of `routes`,
    /// and waits for its admin socket. A start that fails stops the Caddy
    /// that it started.
    pub(super) fn start_locked(&self, routes: &[Route]) -> Result<Begun, ProxyError> {
        let socket = self.settings.socket();
        let bytes = socket.as_os_str().len();
        if bytes > MOST_SOCKET_BYTES {
            return Err(ProxyError::SocketPathTooLong {
                path: socket,
                bytes,
            });
        }
        self.write_token()?;
        let mode = self.mode();
        for (address, key) in mode.addresses(&self.settings) {
            ports::can_bind(address).map_err(|error| {
                #[expect(clippy::wildcard_enum_match_arm, reason = "std::io::ErrorKind is #[non_exhaustive], and stable Rust cannot name all of its variants")]
                let refusal = match error.kind() {
                    io::ErrorKind::AddrInUse => self.pid().map_or_else(
                        || ProxyError::PortHeld {
                            address,
                            key,
                            config: self.settings.config.clone(),
                        },
                        |pid| ProxyError::OwnCaddySilent { address, pid },
                    ),
                    io::ErrorKind::PermissionDenied => ProxyError::PortDenied {
                        address,
                        key,
                        config: self.settings.config.clone(),
                    },
                    _ => ProxyError::StartFailed {
                        message: format!("{address}: {error}"),
                    },
                };
                refusal
            })?;
        }
        let (caddy, _) = self.program()?;
        let config = caddy_config::render(&self.settings, routes, mode.listen());
        let text = serde_json::to_vec_pretty(&config).map_err(|error| ProxyError::StartFailed {
            message: error.to_string(),
        })?;
        store::replace_file(&self.settings.bootstrap(), &text)?;
        store::private_dir(&self.settings.caddy_data())?;
        match fs::remove_file(&socket) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(source) => {
                return Err(Error::Unwritable {
                    path: socket,
                    source,
                }
                .into());
            }
        }
        let start_failed = |message: String| ProxyError::StartFailed { message };
        let id = WorkspaceId::try_from(WORKSPACE.to_owned())
            .map_err(|error| start_failed(error.to_string()))?;
        let workspace = PhaseWorkspace::try_from(WORKSPACE.to_owned())
            .map_err(|error| start_failed(error.to_string()))?;
        let app = AppName::try_from("caddy".to_owned())
            .map_err(|error| start_failed(error.to_string()))?;
        let main = ProcessName::try_from(crate::phase_plan::MAIN.to_owned())
            .map_err(|error| start_failed(error.to_string()))?;
        let mut process_plan = ProcessPlan::new(
            main,
            vec![
                caddy.display().to_string(),
                "run".to_owned(),
                "--config".to_owned(),
                self.settings.bootstrap().display().to_string(),
            ],
        );
        let mut limits = RestartLimits::default();
        limits.resolve = Resolve::Never;
        process_plan.restart = Restart::on_failure(limits);
        process_plan.ready = Some(Probe::new(ProbeCheck::log(
            "serving initial configuration".to_owned(),
        )));
        process_plan.ready_timeout = START_WAIT;
        let mut app_plan = AppPlan::new(
            app,
            RunnerKind::Host,
            Source::checkout(self.settings.dir(), None),
        );
        app_plan.processes = vec![process_plan];
        let plan = Plan::new(workspace, id, vec![app_plan])
            .map_err(|error| start_failed(error.to_string()))?;
        let begun = self.run_caddy(&plan)?;
        self.wait_for_socket()
            .inspect_err(|_| self.stop_failed(begun))?;
        Ok(begun)
    }

    /// Starts Caddy as `plan` says, unless phase already runs it.
    fn run_caddy(&self, plan: &Plan) -> Result<Begun, ProxyError> {
        let start_failed = |message: String| ProxyError::StartFailed { message };
        let now = clock::now();
        let report = self
            .phase
            .up(
                plan,
                &Selection::All,
                &NoEnvironment,
                UpDeadlines::new(now, now + START_WAIT + START_WAIT),
                &Cancel::new(),
            )
            .map_err(|error| start_failed(error.to_string()))?;
        let mut begun = Begun::Before;
        for app in &report.apps {
            match &app.outcome {
                AppOutcome::Failed { problem, .. } => {
                    return Err(start_failed(self.why_ended(problem)));
                }
                AppOutcome::Errored { message, .. } => return Err(start_failed(message.clone())),
                AppOutcome::StartUncertain => {
                    self.stop_failed(Begun::Now);
                    return Err(start_failed(
                        "phase does not know whether Caddy started".to_owned(),
                    ));
                }
                AppOutcome::Started | AppOutcome::Restarted => begun = Begun::Now,
                AppOutcome::AlreadyRunning
                | AppOutcome::NotStarted
                | AppOutcome::Stopped
                | AppOutcome::Untouched
                | AppOutcome::NotRunning
                | AppOutcome::KeptRunning { .. }
                | AppOutcome::StopUncertain
                | AppOutcome::Left => {}
                _ => {}
            }
        }
        Ok(begun)
    }

    /// Waits until Caddy listens on its admin socket.
    fn wait_for_socket(&self) -> Result<(), ProxyError> {
        let socket = self.settings.socket();
        let deadline = clock::now() + START_WAIT;
        while UnixStream::connect(&socket).is_err() {
            if clock::now() >= deadline {
                return Err(ProxyError::StartFailed {
                    message: format!(
                        "the admin socket {} did not appear within {} seconds",
                        in_quotes(&socket.display()),
                        in_quotes(&START_WAIT.as_secs())
                    ),
                });
            }
            pause(POLL_INTERVAL);
        }
        Ok(())
    }

    /// Stops Caddy through phase and removes its socket.
    pub(super) fn stop_locked(&self) -> Result<(), ProxyError> {
        let id = WorkspaceId::try_from(WORKSPACE.to_owned()).map_err(|error| {
            ProxyError::StartFailed {
                message: error.to_string(),
            }
        })?;
        self.phase
            .down(&id, &Selection::All, clock::now() + STOP_WAIT)
            .map_err(|error| ProxyError::StartFailed {
                message: error.to_string(),
            })?;
        let _ = fs::remove_file(self.settings.socket());
        Ok(())
    }

    /// Returns Caddy's process id, when phase has it.
    pub(super) fn pid(&self) -> Option<u32> {
        let id = WorkspaceId::try_from(WORKSPACE.to_owned()).ok()?;
        let status = self.phase.status(&id, None).ok()?;
        status.rows.iter().find_map(|row| match row.handle {
            Some(Handle::Pid { pid, .. }) => Some(pid),
            _ => None,
        })
    }
}
