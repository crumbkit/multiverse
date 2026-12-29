//! Checks a `[processes.<name>]` table.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use phase::{BadLogPattern, LogPattern};
use toml::Spanned;

use super::parse::stays_inside;
use super::permissions::{Granted, check_permissions};
use super::raw::{RawProcess, RawReady};
use super::starmap_file::check_starmap;
use super::{
    Command, CommandKey, DEFAULT_READY_TIMEOUT, EnvValue, Errors, MOST_READY_SECONDS,
    ManifestError, Process, Ready, ReadyCheck, other_units,
};
use crate::name::{is_quotable, is_unit_name, quoted, quoted_path};

/// The directory that a manifest's paths are relative to, for the checks
/// of its processes' paths.
pub(super) struct Root<'a> {
    /// The folders of the workspace's checkouts, for a workspace manifest
    /// of several checkouts, or empty.
    pub(super) checkouts: &'a [String],
    /// The directory on disk, when the manifest was read against one, or
    /// `None` when it was parsed alone.
    pub(super) checkout: Option<&'a Path>,
}

/// Returns the port placeholder that a hint or a warning names for
/// the port `port`: `{port.<port>}` when a message may quote the port, and
/// otherwise `{port.<name>}`, which shows the form without the name.
pub(super) fn port_placeholder(port: &str) -> String {
    if is_quotable(port) {
        format!("`{{port.{port}}}`")
    } else {
        "`{port.<name>}`".to_owned()
    }
}

/// Checks one raw process against the declared `ports` and process
/// `names`, and its paths against `root`, and returns it.
pub(super) fn check_process(
    errors: &Errors<'_>,
    name: &Spanned<String>,
    raw: &RawProcess,
    ports: &[String],
    names: &BTreeSet<&str>,
    root: &Root<'_>,
) -> Result<Process, ManifestError> {
    let checkouts = root.checkouts;
    let process = name.get_ref();
    if !is_unit_name(process) {
        return Err(errors.invalid(
            &name.span(),
            format!("{process_q} is not a process name, which holds 1 to 64 letters, digits, '-' and '_'", process_q = quoted(process)),
        ));
    }
    let oneshot = other_units::check_oneshot(errors, process, raw)?;
    let holder = format!("the process {}", quoted(process));
    let argv = Command::new(raw.argv.get_ref().clone())
        .map_err(|bad| errors.invalid(&raw.argv.span(), bad.sentence(&holder, CommandKey::Argv)))?;
    let build = raw
        .build
        .as_ref()
        .map(|build| {
            Command::new(build.get_ref().clone()).map_err(|bad| {
                errors.invalid(&build.span(), bad.sentence(&holder, CommandKey::Build))
            })
        })
        .transpose()?;
    let cwd = match &raw.cwd {
        Some(cwd) => {
            let path = PathBuf::from(cwd.get_ref());
            if !stays_inside(&path) {
                return Err(errors.invalid(
                    &cwd.span(),
                    format!(
                        "the cwd {} of {process_q} is not a relative path inside the repository",
                        quoted_path(Path::new(cwd.get_ref())),
                        process_q = quoted(process)
                    ),
                ));
            }
            path
        }
        None => PathBuf::from("."),
    };
    let starmap = raw
        .starmap
        .as_ref()
        .map(|starmap| check_starmap(errors, process, starmap, root))
        .transpose()?;
    let declared = |port: &Spanned<String>| {
        if ports.contains(port.get_ref()) {
            Ok(port.get_ref().clone())
        } else {
            Err(errors.invalid(
                &port.span(),
                format!(
                    "the process {process_q} names the port {}, which `ports` does not declare",
                    quoted(port.get_ref()),
                    process_q = quoted(process)
                ),
            ))
        }
    };
    let env = check_env(errors, process, raw, ports)?;
    let templated: BTreeSet<String> = env
        .values()
        .flat_map(EnvValue::ports)
        .map(str::to_owned)
        .collect();
    let mut port_variables = BTreeMap::new();
    for (variable, port) in &raw.ports {
        check_variable(errors, process, variable)?;
        if env.contains_key(variable.get_ref()) {
            return Err(errors.invalid(
                &variable.span(),
                format!(
                    "the process {process_q} sets {} both in `env` and in `ports`",
                    quoted(variable.get_ref()),
                    process_q = quoted(process)
                ),
            ));
        }
        port_variables.insert(variable.get_ref().clone(), declared(port)?);
    }
    let listen = match &raw.listen {
        Some(listen) => {
            let port = declared(listen)?;
            if !port_variables.values().any(|received| received == &port)
                && !templated.contains(&port)
            {
                let placeholder = port_placeholder(&port);
                return Err(errors.invalid(
                    &listen.span(),
                    format!(
                        "the process {process_q} listens on {port_q}, which it does not receive; add a variable for it to `ports`, or name it in an `env` value as {placeholder}",
                    process_q = quoted(process), port_q = quoted(&port)
                    ),
                ));
            }
            Some(port)
        }
        None => None,
    };
    let ready = check_ready(
        errors,
        process,
        raw,
        listen.as_ref(),
        |port| port_variables.values().any(|received| received == port) || templated.contains(port),
        &declared,
    )?;
    let other_units::Dependencies {
        own: depends_on,
        other: mut other_units,
    } = other_units::check_dependencies(errors, process, &raw.depends_on, names)?;
    let permissions = match &raw.permissions {
        Some(permissions) => Some(check_permissions(
            errors,
            process,
            permissions,
            &Granted {
                ports,
                listen: listen.as_ref(),
                receives: &|port| {
                    port_variables.values().any(|received| received == port)
                        || templated.contains(port)
                },
                names,
                depends_on: &depends_on,
                other_units: &other_units,
                checkouts,
            },
        )?),
        None => None,
    };
    other_units::mark_connected(&mut other_units, raw);
    Ok(Process {
        oneshot,
        argv,
        cwd,
        env,
        ports: port_variables,
        listen,
        ready,
        depends_on: other_units::apps(&depends_on),
        other_units,
        permissions,
        needs: Vec::new(),
        build,
        gate: check_gate(errors, process, raw)?,
        hosts: Vec::new(),
        starmap,
    })
}

/// Returns whether the build of the process `process` waits for a place, which
/// it does unless `gate` is false. `gate = false` fails on its line when the
/// process has no `build`, because nothing else of a process waits for one.
fn check_gate(errors: &Errors<'_>, process: &str, raw: &RawProcess) -> Result<bool, ManifestError> {
    match &raw.gate {
        Some(gate) if !*gate.get_ref() && raw.build.is_none() => Err(errors.invalid(
            &gate.span(),
            format!(
                "the process {process_q} sets `gate = false` and has no `build`, and only a build waits for a place",
                process_q = quoted(process)
            ),
        )),
        Some(gate) => Ok(*gate.get_ref()),
        None => Ok(true),
    }
}

/// Checks the `env` table of the process `process`: each variable's name,
/// and each value's braces and the ports that its placeholders name.
fn check_env(
    errors: &Errors<'_>,
    process: &str,
    raw: &RawProcess,
    ports: &[String],
) -> Result<BTreeMap<String, EnvValue>, ManifestError> {
    let mut env = BTreeMap::new();
    for (variable, value) in &raw.env {
        check_variable(errors, process, variable)?;
        let parsed = EnvValue::parse(value.get_ref()).map_err(|bad| {
            errors.invalid(
                &value.span(),
                bad.sentence(quoted(variable.get_ref()), quoted(process)),
            )
        })?;
        if let Some(port) = parsed
            .ports()
            .find(|port| !ports.iter().any(|declared| declared == port))
        {
            return Err(errors.invalid(
                &value.span(),
                format!(
                    "the value of {} in {process_q} names the port {port_q}, which `ports` does not declare",
                    quoted(variable.get_ref()), process_q = quoted(process), port_q = quoted(port)
                ),
            ));
        }
        env.insert(variable.get_ref().clone(), parsed);
    }
    Ok(env)
}

/// Checks the `ready` table of the process `process`, whose listen port is
/// `listen` and which receives the ports that `receives` accepts, and
/// returns its readiness check. `declared` checks that a port is declared.
fn check_ready(
    errors: &Errors<'_>,
    process: &str,
    raw: &RawProcess,
    listen: Option<&String>,
    receives: impl Fn(&String) -> bool,
    declared: &impl Fn(&Spanned<String>) -> Result<String, ManifestError>,
) -> Result<Option<Ready>, ManifestError> {
    Ok(match &raw.ready {
        Some(spanned) => {
            let ready = spanned.get_ref();
            let timeout = ready_timeout(errors, process, ready)?;
            let check = match (&ready.port, &ready.log) {
                (Some(_), Some(_)) => {
                    return Err(errors.invalid(
                        &spanned.span(),
                        format!(
                            "the `ready` table of {process_q} sets both `port` and `log`, and a readiness check waits for one of them",
                        process_q = quoted(process)
                        ),
                    ));
                }
                (None, Some(log)) => {
                    let pattern = LogPattern::new(log.get_ref()).map_err(|bad| {
                        let message = match &bad {
                            BadLogPattern::Empty => {
                                format!("the `log` pattern of {process_q} is empty", process_q = quoted(process))
                            }
                            BadLogPattern::Invalid(problem) => format!(
                                "the `log` pattern of {process_q} is not a regular expression: {}", crate::printable::in_quotes(problem),
                            process_q = quoted(process)
                            ),
                        };
                        errors.invalid(&log.span(), message)
                    })?;
                    ReadyCheck::Log(pattern)
                }
                (Some(port), None) => {
                    let port_name = declared(port)?;
                    if listen != Some(&port_name) && !receives(&port_name) {
                        return Err(errors.invalid(
                            &port.span(),
                            format!(
                                "the readiness port {port_name_q} of {process_q} is neither its listen port nor a port it receives",
                            port_name_q = quoted(&port_name), process_q = quoted(process)
                            ),
                        ));
                    }
                    ReadyCheck::Port(port_name)
                }
                (None, None) => ReadyCheck::Port(listen.cloned().ok_or_else(|| {
                    errors.invalid(
                        &raw.argv.span(),
                        format!(
                            "the `ready` table of {process_q} names no port or log pattern, and the process has no `listen` port to default to",
                        process_q = quoted(process)
                        ),
                    )
                })?),
            };
            Some(Ready { check, timeout })
        }
        None => listen.cloned().map(|port| Ready {
            check: ReadyCheck::Port(port),
            timeout: DEFAULT_READY_TIMEOUT,
        }),
    })
}

/// Checks that `variable` is a valid environment variable name.
pub(super) fn check_variable(
    errors: &Errors<'_>,
    process: &str,
    variable: &Spanned<String>,
) -> Result<(), ManifestError> {
    if phase::is_variable_name(variable.get_ref()) {
        Ok(())
    } else {
        Err(errors.invalid(
            &variable.span(),
            format!(
                "{} of {process_q} is not an environment variable name",
                quoted(variable.get_ref()),
                process_q = quoted(process)
            ),
        ))
    }
}

/// Returns the timeout of the readiness check `ready` of `unit`.
pub(super) fn ready_timeout(
    errors: &Errors<'_>,
    unit: &str,
    ready: &RawReady,
) -> Result<Duration, ManifestError> {
    match &ready.timeout_seconds {
        Some(seconds) if (1..=MOST_READY_SECONDS).contains(seconds.get_ref()) => {
            Ok(Duration::from_secs(*seconds.get_ref()))
        }
        Some(seconds) => Err(errors.invalid(
            &seconds.span(),
            format!(
                "timeout_seconds of {unit_q} is not between 1 and {MOST_READY_SECONDS}",
                unit_q = quoted(unit)
            ),
        )),
        None => Ok(DEFAULT_READY_TIMEOUT),
    }
}
