//! The rules for an app's processes: their commands, variables, ports and
//! probes, and the options of the container that they run in.

use std::path::{Component, Path};

use super::{ContainerProblem, ProcessProblem};
use crate::name::{PortName, is_loader_variable, is_variable_name};
use crate::plan::container::is_volume_owner;
use crate::plan::probe::{
    BadLogPattern, HttpStatus, JsonExpectation, JsonScalar, LEAST_PUBLISHED_PROBE_TIMEOUT,
    LogPattern, MOST_EXPECTED_STRING_BYTES, MOST_JSON_EXPECTATIONS, ProbeCheck, is_sendable_path,
};
use crate::plan::restart::Restart;
use crate::plan::{
    AppPlan, MOST_READY_TIMEOUT, MOST_STOP_GRACE, ProcessKind, ProcessPlan, RunnerKind,
};
use crate::source::Source;

/// Reports whether `owner` is a numeric `uid:gid`, such as `999:999`.
fn is_uid_gid(owner: &str) -> bool {
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
    owner
        .split_once(':')
        .is_some_and(|(uid, gid)| digits(uid) && digits(gid))
}

/// Checks an app's container options.
pub(super) fn check_container(app: &AppPlan) -> Result<(), ContainerProblem> {
    let options = &app.container;
    if app.runner == RunnerKind::Host {
        let empty = options.mounts.is_empty()
            && options.caches.is_empty()
            && options.user.is_none()
            && options.owner.is_none();
        return if empty {
            Ok(())
        } else {
            Err(ContainerProblem::OnHostApp)
        };
    }
    for mount in &options.mounts {
        if !mount.source.is_absolute() {
            return Err(ContainerProblem::RelativeHostPath(mount.source.clone()));
        }
    }
    let targets = options
        .mounts
        .iter()
        .map(|mount| &mount.target)
        .chain(options.caches.values());
    for target in targets {
        if !target.is_absolute() {
            return Err(ContainerProblem::RelativeContainerPath(target.clone()));
        }
    }
    if options.user.as_ref().is_some_and(String::is_empty) {
        return Err(ContainerProblem::EmptyUser);
    }
    if let Some(owner) = options
        .owner
        .as_ref()
        .filter(|owner| !is_volume_owner(owner))
    {
        return Err(ContainerProblem::BadOwner(owner.clone()));
    }
    Ok(())
}

/// Reports whether `path` is relative and stays within the directory it is
/// relative to.
fn stays_inside(path: &Path) -> bool {
    path.components()
        .all(|component| matches!(component, Component::Normal(_) | Component::CurDir))
}

/// Reports whether `path` stays within the directory it is relative to and
/// names something below it, which `.` and an empty path do not.
pub(super) fn names_file_inside(path: &Path) -> bool {
    stays_inside(path)
        && path
            .components()
            .any(|component| matches!(component, Component::Normal(_)))
}

/// Checks one process against its app.
pub(super) fn check_process(app: &AppPlan, process: &ProcessPlan) -> Result<(), ProcessProblem> {
    if app.runner == RunnerKind::Host {
        match process.run.first() {
            None => return Err(ProcessProblem::EmptyCommand),
            Some(program) if program.is_empty() => return Err(ProcessProblem::EmptyProgram),
            Some(_) => {}
        }
    }
    let no_program = matches!(app.source, Source::Checkout { build: None, .. });
    if no_program && process.run.iter().any(|part| part.contains("{program}")) {
        return Err(ProcessProblem::ProgramWithoutBuild);
    }
    if let Some(depend) = process
        .depends
        .iter()
        .find(|depend| !app.processes.iter().any(|other| &other.name == *depend))
    {
        return Err(ProcessProblem::UnknownDependency(depend.clone()));
    }
    if process.cwd.as_deref().is_some_and(|cwd| !stays_inside(cwd)) {
        return Err(ProcessProblem::CwdOutsideApp);
    }
    if let Some(name) = process.env.iter().find(|name| !is_variable_name(name)) {
        return Err(ProcessProblem::BadVariableName(name.clone()));
    }
    if let Some(name) = process.env.iter().find(|name| is_loader_variable(name)) {
        return Err(ProcessProblem::LoaderVariable(name.clone()));
    }
    if let Some(name) = process
        .optional_env
        .iter()
        .find(|name| !process.env.contains(*name))
    {
        return Err(ProcessProblem::UndeclaredOptional(name.clone()));
    }
    if let Some(name) = process
        .compared
        .iter()
        .find(|name| !process.env.contains(*name))
    {
        return Err(ProcessProblem::UndeclaredCompared(name.clone()));
    }
    if let Some(name) = process.compared.iter().find(|name| app.is_secret(name)) {
        return Err(ProcessProblem::SecretCompared(name.clone()));
    }
    if let Some(owner) = process
        .secret_owner
        .as_ref()
        .filter(|owner| !is_uid_gid(owner))
    {
        return Err(ProcessProblem::BadSecretOwner(owner.clone()));
    }
    if process.ready_timeout.is_zero() || process.ready_timeout > MOST_READY_TIMEOUT {
        return Err(ProcessProblem::ReadyTimeoutOutOfRange);
    }
    if process.stop.grace > MOST_STOP_GRACE {
        return Err(ProcessProblem::StopGraceOutOfRange);
    }
    check_ports(app, process)?;
    if let ProcessKind::Oneshot { .. } = process.kind {
        if process.ready.is_some() {
            return Err(ProcessProblem::OneshotWithProbe);
        }
        if process.restart != Restart::No {
            return Err(ProcessProblem::OneshotRestarts);
        }
        if process.port.is_some() {
            return Err(ProcessProblem::OneshotWithPort);
        }
    }
    check_probe(app, process)
}

/// Checks a process's listen port, published ports and volumes.
fn check_ports(app: &AppPlan, process: &ProcessPlan) -> Result<(), ProcessProblem> {
    let named = process.port.iter().chain(process.publish.keys());
    if let Some(port) = named
        .into_iter()
        .find(|port| !app.ports.contains_key(*port))
    {
        return Err(ProcessProblem::UnknownPort(port.clone()));
    }
    if app.runner == RunnerKind::Host {
        if process.publish.is_empty()
            && process.volumes.is_empty()
            && process.secret_delivery.is_file()
            && process.secret_owner.is_none()
        {
            return Ok(());
        }
        return Err(ProcessProblem::ContainerFieldOnHost);
    }
    if let Some(target) = process
        .volumes
        .values()
        .find(|target| !target.is_absolute())
    {
        return Err(ProcessProblem::RelativeContainerPath(target.clone()));
    }
    Ok(())
}

/// Returns the port that the HTTP or TCP probe `check` of the container
/// process `process` asks and that the process does not publish. phase
/// reaches a container's port only through its published host port.
fn unpublished_probe_port(
    app: &AppPlan,
    process: &ProcessPlan,
    check: &ProbeCheck,
) -> Option<PortName> {
    if app.runner != RunnerKind::Container {
        return None;
    }
    let port = match check {
        ProbeCheck::Http { .. } => process.port.as_ref()?,
        ProbeCheck::Tcp { port } => port,
        ProbeCheck::Command { .. } | ProbeCheck::Log { .. } => return None,
    };
    (!process.publish.contains_key(port)).then(|| port.clone())
}

/// Checks a process's readiness probe.
fn check_probe(app: &AppPlan, process: &ProcessPlan) -> Result<(), ProcessProblem> {
    let Some(probe) = &process.ready else {
        return Ok(());
    };
    if probe.period.is_zero() || probe.timeout.is_zero() {
        return Err(ProcessProblem::ZeroProbeTime);
    }
    check_probe_check(app, process, &probe.check)?;
    if let Some(port) = unpublished_probe_port(app, process, &probe.check) {
        return Err(ProcessProblem::ProbePortUnpublished(port));
    }
    if app.runner == RunnerKind::Container
        && matches!(probe.check, ProbeCheck::Tcp { .. })
        && probe.timeout < LEAST_PUBLISHED_PROBE_TIMEOUT
    {
        return Err(ProcessProblem::PublishedProbeTimeoutTooShort);
    }
    Ok(())
}

/// Checks what one attempt of a process's readiness probe checks.
fn check_probe_check(
    app: &AppPlan,
    process: &ProcessPlan,
    check: &ProbeCheck,
) -> Result<(), ProcessProblem> {
    match check {
        ProbeCheck::Http { .. } if process.port.is_none() => {
            Err(ProcessProblem::HttpProbeWithoutPort)
        }
        ProbeCheck::Http { path, .. } if !path.starts_with('/') => {
            Err(ProcessProblem::HttpPathWithoutSlash)
        }
        ProbeCheck::Http { path, .. } if !is_sendable_path(path) => {
            Err(ProcessProblem::HttpPathUnsendable)
        }
        ProbeCheck::Http { status, json, .. } => check_http_expectations(*status, json),
        ProbeCheck::Tcp { port } if !app.ports.contains_key(port) => {
            Err(ProcessProblem::UnknownPort(port.clone()))
        }
        ProbeCheck::Log { pattern } => match LogPattern::new(pattern) {
            Ok(_) => Ok(()),
            Err(BadLogPattern::Empty) => Err(ProcessProblem::EmptyLogPattern),
            Err(BadLogPattern::Invalid(reason)) => Err(ProcessProblem::BadLogPattern { reason }),
        },
        ProbeCheck::Command { run } if run.is_empty() => Err(ProcessProblem::EmptyProbeCommand),
        ProbeCheck::Tcp { .. } | ProbeCheck::Command { .. } => Ok(()),
    }
}

/// Checks the expected status and the JSON expectations of an HTTP probe.
fn check_http_expectations(
    status: Option<HttpStatus>,
    json: &[JsonExpectation],
) -> Result<(), ProcessProblem> {
    if let Some(status) = status.filter(|status| !(100..=599).contains(&status.get())) {
        return Err(ProcessProblem::HttpStatusOutOfRange(status.get()));
    }
    if json.len() > MOST_JSON_EXPECTATIONS {
        return Err(ProcessProblem::TooManyJsonExpectations);
    }
    for expectation in json {
        if !expectation.pointer.is_valid() {
            return Err(ProcessProblem::BadJsonPointer(expectation.pointer.clone()));
        }
        if let Some(JsonScalar::String(text)) = &expectation.equals
            && text.len() > MOST_EXPECTED_STRING_BYTES
        {
            return Err(ProcessProblem::JsonStringTooLong(
                expectation.pointer.clone(),
            ));
        }
    }
    Ok(())
}
