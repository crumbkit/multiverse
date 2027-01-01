//! The rules for an app's processes: their commands, variables, ports and
//! probes.

use std::path::{Component, Path};

use super::ProcessProblem;
use crate::name::{is_loader_variable, is_variable_name};
use crate::plan::probe::{
    BadLogPattern, HttpStatus, JsonExpectation, JsonScalar, LogPattern, MOST_EXPECTED_STRING_BYTES,
    MOST_JSON_EXPECTATIONS, ProbeCheck, is_sendable_path,
};
use crate::plan::restart::Restart;
use crate::plan::{AppPlan, MOST_READY_TIMEOUT, MOST_STOP_GRACE, ProcessKind, ProcessPlan};
use crate::source::Source;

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
    match process.run.first() {
        None => return Err(ProcessProblem::EmptyCommand),
        Some(program) if program.is_empty() => return Err(ProcessProblem::EmptyProgram),
        Some(_) => {}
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
    if process.ready_timeout.is_zero() || process.ready_timeout > MOST_READY_TIMEOUT {
        return Err(ProcessProblem::ReadyTimeoutOutOfRange);
    }
    if process.stop.grace > MOST_STOP_GRACE {
        return Err(ProcessProblem::StopGraceOutOfRange);
    }
    if let Some(port) = process
        .port
        .iter()
        .find(|port| !app.ports.contains_key(*port))
    {
        return Err(ProcessProblem::UnknownPort(port.clone()));
    }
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

/// Checks a process's readiness probe.
fn check_probe(app: &AppPlan, process: &ProcessPlan) -> Result<(), ProcessProblem> {
    let Some(probe) = &process.ready else {
        return Ok(());
    };
    if probe.period.is_zero() || probe.timeout.is_zero() {
        return Err(ProcessProblem::ZeroProbeTime);
    }
    check_probe_check(app, process, &probe.check)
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
