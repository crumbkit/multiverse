//! Plans the app of a host process: its command, ports, readiness probe,
//! compared values, and the values of its variables.

use std::collections::{BTreeMap, BTreeSet};

use phase::{AppName, AppPlan, Probe, ProbeCheck, ProcessKind, ProcessPlan, RunnerKind, Source};

use super::environment::name_variables;
use super::services::{service_depends, service_inputs};
use super::{
    Inputs, PHASE_SETS, Unrunnable, UnrunnableKind, app_ports, main_process, placed, port_name,
    provided, secrets,
};
use crate::manifest::{Process, ReadyCheck};
use crate::needs;
use crate::redacted::Redacted;
use crate::runs::ProcessNote;
use crate::service::Login;

/// The plan of a host process, the values of its variables, and what the
/// plan found about it.
pub(super) struct HostApp {
    /// The plan of the process's app.
    pub(super) plan: AppPlan,
    /// The values of its variables.
    pub(super) vars: Vec<(String, Redacted)>,
    /// The values that phase compares, which the plan names.
    pub(super) compared: Vec<(String, Redacted)>,
    /// Each secret value that the plan gives the process: its passwords for the
    /// services, and each provided value that starmap holds as a secret.
    pub(super) hidden: Vec<Redacted>,
    /// One note for each provided variable that the plan leaves unset.
    pub(super) notes: Vec<ProcessNote>,
    /// What the dependency plan records of the process.
    pub(super) needs: needs::UnitPlan,
}

/// Returns the plan of the host process `process`, named `app`, the
/// values of its variables, and one note for each provided variable that
/// the plan leaves unset.
pub(super) fn host_app(
    inputs: &Inputs<'_>,
    app: &AppName,
    process: &Process,
) -> Result<HostApp, Unrunnable> {
    let name = app.as_str();
    if let Some(variable) = process
        .env
        .keys()
        .chain(process.ports.keys())
        .find(|variable| PHASE_SETS.contains(&variable.as_str()))
    {
        return Err(Unrunnable {
            kind: UnrunnableKind::Plan,
            unit: Some(name.to_owned()),
            message: format!(
                "the process `{name}` sets {variable}, which phase gives every process from mxv's own environment"
            ),
        });
    }
    let mut vars: BTreeMap<String, Redacted> = inputs
        .caller
        .passed()
        .map(|(variable, value)| (variable.clone(), value.clone()))
        .collect();
    // The proxy's variables come first, so a variable of the manifest with
    // the same name replaces them.
    let mut proxied = inputs.urls.shared();
    if let Some(port) = &process.listen {
        proxied.extend(inputs.urls.listened(port));
    }
    for (variable, value) in proxied {
        vars.insert(variable, Redacted::new(value));
    }
    // Read the process's starmap file once (if present) for both provided
    // variables and declared secrets.
    let spec_file = provided::spec_of(inputs, name, process)?;
    // The provided variables of the process's starmap file replace the
    // passed-through and proxy variables, and the manifest's own variables
    // below replace them.
    let provision = match &spec_file {
        Some((spec, file)) => provided::values_of_spec(inputs, name, process, spec, file)?,
        None => provided::Provided::default(),
    };
    let provided = &provision.values;
    if let Some(variable) = provided
        .keys()
        .find(|variable| PHASE_SETS.contains(&variable.as_str()))
    {
        return Err(Unrunnable {
            kind: UnrunnableKind::Plan,
            unit: Some(name.to_owned()),
            message: format!(
                "the starmap file of the process `{name}` provides {variable}, which phase gives every process from mxv's own environment"
            ),
        });
    }
    for (variable, value) in provided {
        vars.insert(variable.clone(), Redacted::new(value.clone()));
    }
    for (variable, value) in &process.env {
        vars.insert(variable.clone(), value.render(inputs.ports));
    }
    // The secret and generated variables get no value here: `up` reads
    // them, and the source that adds them hands them to phase when it
    // starts the process. They replace a passed-through or proxy variable
    // of the same name, and the manifest's own variables replace them.
    let planned = match spec_file {
        Some((spec, file)) => secrets::planned_of_spec(inputs, name, process, spec, file)?,
        None => secrets::PlannedSecrets::default(),
    };
    let secret_names = planned.names.clone();
    for variable in &secret_names {
        vars.remove(variable);
    }
    // No variable of the caller's environment whose name starts with
    // `AWS_` passes, so a process that needs a service receives only the
    // AWS variables that mxv sets here.
    let login = Login::of(name, inputs.native.secret.as_ref())
        .with_prefix(inputs.manifest.mysql_prefix.as_deref());
    let serviced = inputs
        .manifest
        .service_variables(process, inputs.ports, &login);
    let compared = compared(inputs, process, &provision, &login, &secret_names);
    let mut set: BTreeSet<&str> = process
        .env
        .keys()
        .chain(process.ports.keys())
        .map(String::as_str)
        .collect();
    set.extend(serviced.keys().map(String::as_str));
    set.extend(provided.keys().map(String::as_str));
    for (variable, value) in &serviced {
        vars.insert(variable.clone(), Redacted::new(value.clone()));
    }
    let used = provided::unit_ports(process);
    for (variable, port) in &process.ports {
        if let Some(number) = inputs.ports.get(port) {
            vars.insert(variable.clone(), Redacted::new(number.to_string()));
        }
    }
    let (source, cwd) = placed(inputs, name, process)?;
    let mut plan = AppPlan::new(
        app.clone(),
        RunnerKind::Host,
        Source::checkout(source.clone(), None),
    );
    plan.ports = app_ports(inputs, name, used)?;
    plan.depends.clone_from(&process.depends_on);
    plan.depends
        .extend(service_depends(inputs.manifest, process)?);
    let mut main = ProcessPlan::new(main_process()?, process.argv.words().to_vec());
    main.cwd = cwd;
    main.inputs = service_inputs(inputs, process);
    name_variables(&mut main, &vars, &set, &secret_names);
    main.compared = compared.keys().cloned().collect();
    main.port = process
        .listen
        .as_deref()
        .map(|port| port_name(name, port))
        .transpose()?;
    if let Some(ready) = &process.ready {
        main.ready = Some(Probe::new(match &ready.check {
            ReadyCheck::Port(port) => ProbeCheck::tcp(port_name(name, port)?),
            ReadyCheck::Log(pattern) => ProbeCheck::log(pattern.as_str().to_owned()),
        }));
        main.ready_timeout = ready.timeout;
    }
    if process.oneshot {
        main.kind = ProcessKind::oneshot(false);
    }
    main.stop.grace = inputs.grace;
    plan.processes = vec![main];
    let notes: Vec<ProcessNote> = provision
        .skipped
        .iter()
        .map(provided::Skipped::note)
        .collect();
    Ok(HostApp {
        plan,
        vars: vars.into_iter().collect(),
        compared: compared.into_iter().collect(),
        hidden: hidden(&provision),
        notes,
        needs: needs::UnitPlan {
            provided: provision.met,
            secrets: planned.received,
            declared_secrets: planned.declared,
            after: process.depends_on.iter().map(ToString::to_string).collect(),
        },
    })
}

/// Returns the values that phase compares to notice that one changed since it
/// started a host process: those that mxv itself sets for the process
/// (manifest `env`, port variables, service variables without passwords, and
/// non-secret provided variables), leaving out caller pass-throughs, proxy
/// `MXV_` variables, and secret/generated variables.
fn compared(
    inputs: &Inputs<'_>,
    process: &Process,
    provided: &provided::Provided,
    login: &Login,
    secrets: &[String],
) -> BTreeMap<String, Redacted> {
    let mut values: BTreeMap<String, Redacted> = provided
        .values
        .iter()
        .filter(|(variable, _)| !provided.secret.contains(*variable))
        .map(|(variable, value)| (variable.clone(), Redacted::new(value.clone())))
        .collect();
    for (variable, value) in &process.env {
        values.insert(variable.clone(), value.render(inputs.ports));
    }
    let serviced =
        inputs
            .manifest
            .service_variables(process, inputs.ports, &login.without_password());
    for (variable, value) in serviced {
        values.insert(variable, Redacted::new(value));
    }
    for (variable, port) in &process.ports {
        if let Some(number) = inputs.ports.get(port) {
            values.insert(variable.clone(), Redacted::new(number.to_string()));
        }
    }
    values.retain(|variable, _| !secrets.contains(variable));
    values
}

/// Returns each value of `provision` that starmap holds as a secret.
fn hidden(provision: &provided::Provided) -> Vec<Redacted> {
    provision
        .values
        .iter()
        .filter(|(variable, _)| provision.secret.contains(*variable))
        .map(|(_, value)| Redacted::new(value.clone()))
        .collect()
}
