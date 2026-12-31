//! The apps that a manifest's services add to its plan: the host app
//! [`SERVICES_APP`], which serves the dynamodb services, the host apps
//! `mxv-aws`, which serves the s3, sqs, kms, ses and sts services, and
//! `mxv-postgres`, `mxv-redis` and `mxv-smtp`, of the `native` module, and
//! the host oneshot
//! [`PROVISION_APP`], which creates the services' resources once the
//! backends are ready.

use std::collections::BTreeSet;
use std::time::Duration;

use phase::{AppName, AppPlan, Probe, ProbeCheck, ProcessKind, ProcessPlan, RunnerKind, Source};

#[cfg(test)]
mod tests;

use super::left_out::{LeftOut, left_out, narrowed};
use super::{Inputs, Unrunnable, UnrunnableKind, app_name, app_ports, main_process, port_name};
use crate::manifest::{Manifest, Process};
use crate::provision::Spec;
use crate::redacted::Redacted;
use crate::service::native::postgres::SECRET_VARIABLE;
use crate::service::{Backend, PROVISION_APP, SERVICES_APP, SERVICES_READY, ServiceKind};

/// How long `up` waits for a backend to become ready. PostgreSQL's first
/// `initdb` takes the longest, a few seconds; `mxv-services` and Rustack
/// are ready in well under a second.
pub(crate) const BACKEND_READY_TIMEOUT: Duration = Duration::from_secs(180);

/// How long `up` waits for the provisioning to complete. It retries each
/// request while a backend's service still starts.
pub(crate) const PROVISION_TIMEOUT: Duration = Duration::from_secs(120);

/// The word that follows the own command on the command line of
/// [`PROVISION_APP`].
const PROVISION_WORD: &str = "provision";

/// The word that follows the own command on the command line of
/// [`SERVICES_APP`].
const SERVICES_WORD: &str = "services";

/// An app and the values of its variables.
pub(super) type Planned = (AppPlan, Vec<(String, Redacted)>);

/// Returns the apps of the manifest's services: each backend in order,
/// then the provisioning. A manifest without services has none.
///
/// # Errors
///
/// Returns [`Unrunnable`] when the workspace holds no port for a backend,
/// or the command of mxv's own apps is unknown.
pub(super) fn service_apps(inputs: &Inputs<'_>) -> Result<Vec<Planned>, Unrunnable> {
    let backends = inputs.manifest.backends();
    if backends.is_empty() {
        return Ok(Vec::new());
    }
    let mut apps = backends
        .into_iter()
        .map(|backend| backend_app(inputs, backend))
        .collect::<Result<Vec<_>, _>>()?;
    apps.push(provision_app(inputs)?);
    Ok(apps)
}

/// Returns the app of `backend`, which serves every service of its kinds in
/// the manifest.
///
/// # Errors
///
/// Returns [`Unrunnable`] when this machine cannot start the backend, such
/// as when its program is not on `PATH`, and as [`service_apps`] does.
pub(super) fn backend_app(inputs: &Inputs<'_>, backend: Backend) -> Result<Planned, Unrunnable> {
    match backend {
        Backend::Services => services_app(inputs),
        Backend::Rustack => super::native::aws_app(inputs),
        Backend::Postgres => super::native::postgres_app(inputs),
        Backend::Redis => super::native::redis_app(inputs),
        Backend::Smtp => super::native::smtp_app(inputs),
        Backend::Mysql => super::native::mysql_app(inputs),
    }
}

/// Returns the plan of the apps of the manifest's services alone, and the
/// values of their variables, which an `up` that selects the services and
/// no process or container runs, and the backends that the plan leaves out:
/// those that this machine cannot start and that are not in `needed`. It
/// plans no process or container, so no process's needs are checked and no
/// other checkout is read.
///
/// # Errors
///
/// Returns the errors of [`left_out`] and [`service_apps`], and
/// [`Unrunnable`] when the apps break one of phase's plan rules.
pub(crate) fn build_services(
    inputs: &Inputs<'_>,
    needed: &BTreeSet<Backend>,
) -> Result<(super::Built, Vec<LeftOut>), Unrunnable> {
    // A server that the plan leaves out keeps its passwords.
    let hidden = super::native::own_secrets(inputs);
    let left = left_out(inputs, needed)?;
    let manifest = narrowed(inputs.manifest, &left);
    let inputs = &Inputs {
        manifest: &manifest,
        ..inputs.clone()
    };
    let mut apps = Vec::new();
    let mut values = std::collections::BTreeMap::new();
    for (plan, vars) in service_apps(inputs)? {
        values.insert(plan.name.clone(), vars);
        apps.push(plan);
    }
    // As in the plan of the whole manifest, phase compares no value of the
    // apps of the services.
    let environment = super::ManifestEnvironment {
        values,
        hidden,
        ..super::ManifestEnvironment::default()
    };
    let built = super::finish(
        inputs,
        apps,
        environment,
        std::collections::BTreeMap::new(),
        crate::needs::Plan::default(),
    )?;
    Ok((built, left))
}

/// Returns the apps that `process` depends on for the services it needs:
/// each of their backends, then [`PROVISION_APP`].
///
/// # Errors
///
/// Returns [`Unrunnable`] when an app's name is not one phase accepts,
/// which never happens for mxv's own names.
pub(super) fn service_depends(
    manifest: &Manifest,
    process: &Process,
) -> Result<Vec<AppName>, Unrunnable> {
    let backends = crate::service::backends(manifest.needed(process).map(|(_, service)| service));
    if backends.is_empty() {
        return Ok(Vec::new());
    }
    backends
        .into_iter()
        .map(Backend::app)
        .chain(std::iter::once(PROVISION_APP))
        .map(app_name)
        .collect()
}

/// Returns the names of the apps of `manifest`'s services, as
/// [`Manifest::service_apps`] lists them.
///
/// # Errors
///
/// Returns [`Unrunnable`] as [`service_depends`] does.
pub(crate) fn service_app_names(manifest: &Manifest) -> Result<Vec<AppName>, Unrunnable> {
    manifest
        .service_apps()
        .iter()
        .map(|name| app_name(name))
        .collect()
}

/// Returns the backend apps of the services that `process` needs, which a
/// sandboxed process may connect to. phase's sandbox lets an app connect
/// only to the ports of the apps in its permissions' `connect` set, so
/// mxv adds these for a process whose `needs` names the services.
pub(super) fn service_connects(manifest: &Manifest, process: &Process) -> Vec<String> {
    crate::service::backends(manifest.needed(process).map(|(_, service)| service))
        .into_iter()
        .map(|backend| backend.app().to_owned())
        .collect()
}

/// Returns the inputs of `process` that come from the services it needs:
/// the database index of each redis service, so that `up` restarts the
/// process with its new URL when a service added, removed or renamed
/// before it moves its index, and for a process that needs a postgres or
/// mysql service the fingerprint of the workspace's secret, so that `up`
/// restarts it with its new password when the secret is new.
pub(super) fn service_inputs(
    inputs: &Inputs<'_>,
    process: &Process,
) -> std::collections::BTreeMap<String, String> {
    let manifest = inputs.manifest;
    let mut values = crate::service::native::redis::index_inputs(
        &manifest.services,
        manifest.needed(process).map(|(name, _)| name.as_str()),
    );
    if manifest
        .needed(process)
        .any(|(_, service)| matches!(service.kind, ServiceKind::Postgres | ServiceKind::Mysql))
    {
        values.extend(super::native::secret_input(inputs));
    }
    values
}

/// Returns the command that starts one of mxv's own apps, `word` and then
/// `arguments` after the own command.
pub(super) fn own_command(
    inputs: &Inputs<'_>,
    app: &str,
    word: &str,
    arguments: impl IntoIterator<Item = String>,
) -> Result<Vec<String>, Unrunnable> {
    let mut command = inputs.own_command.clone().ok_or_else(|| Unrunnable {
        kind: UnrunnableKind::Plan,
        unit: Some(app.to_owned()),
        message: format!("mxv cannot find its own program, which runs `{app}`"),
    })?;
    command.push(word.to_owned());
    command.extend(arguments);
    Ok(command)
}

/// Returns the host app [`SERVICES_APP`], which runs mxv as
/// `mxv phase services` with one `<kind>=<port>` argument for each kind it
/// serves, and listens on each kind's port of the workspace's ledger. It
/// is ready once it writes [`SERVICES_READY`], after every listener is
/// bound, and it receives no variable.
fn services_app(inputs: &Inputs<'_>) -> Result<Planned, Unrunnable> {
    let kinds: BTreeSet<ServiceKind> = inputs
        .manifest
        .services
        .values()
        .map(|service| service.kind)
        .filter(|kind| kind.backend() == Backend::Services)
        .collect();
    let mut arguments = Vec::new();
    for kind in &kinds {
        let port = inputs
            .ports
            .get(kind.port())
            .copied()
            .ok_or_else(|| Unrunnable {
                kind: UnrunnableKind::Plan,
                unit: Some(SERVICES_APP.to_owned()),
                message: format!(
                    "the workspace holds no host port for the port `{}` of `{SERVICES_APP}`",
                    kind.port()
                ),
            })?;
        arguments.push(format!("{kind}={port}"));
    }
    let run = own_command(inputs, SERVICES_APP, SERVICES_WORD, arguments)?;
    let mut plan = AppPlan::new(
        app_name(SERVICES_APP)?,
        RunnerKind::Host,
        Source::checkout(inputs.checkout.to_path_buf(), None),
    );
    plan.ports = app_ports(inputs, SERVICES_APP, kinds.iter().map(|kind| kind.port()))?;
    let mut main = ProcessPlan::new(main_process()?, run);
    // phase checks before the start that nothing else holds the port.
    main.port = kinds
        .first()
        .map(|kind| port_name(SERVICES_APP, kind.port()))
        .transpose()?;
    main.ready = Some(Probe::new(ProbeCheck::log(format!("^{SERVICES_READY}$"))));
    main.ready_timeout = BACKEND_READY_TIMEOUT;
    main.stop.grace = inputs.grace;
    plan.processes = vec![main];
    Ok((plan, Vec::new()))
}

/// Returns what the provisioning creates for the services of
/// `inputs.manifest`.
pub(super) fn spec(inputs: &Inputs<'_>) -> Spec {
    let client = super::native::mysql_client(inputs);
    Spec::of(
        inputs.manifest,
        inputs.ports,
        &super::native::psql(inputs),
        (&client, inputs.native.data.as_ref()),
        super::native::aws_server(inputs),
    )
}

/// Returns the host app [`PROVISION_APP`], a oneshot that runs the
/// provisioning command with the resources of every service and the
/// backends' host ports as one JSON argument. It runs again whenever a
/// backend restarted, which loses the resources of its memory, and
/// whenever the tables, buckets, queues or keys change, or on Floci the
/// roles.
fn provision_app(inputs: &Inputs<'_>) -> Result<Planned, Unrunnable> {
    let spec = spec(inputs);
    let run = own_command(inputs, PROVISION_APP, PROVISION_WORD, [spec.to_argument()])?;
    let mut plan = AppPlan::new(
        app_name(PROVISION_APP)?,
        RunnerKind::Host,
        Source::checkout(inputs.checkout.to_path_buf(), None),
    );
    plan.depends = inputs
        .manifest
        .backends()
        .into_iter()
        .map(|backend| app_name(backend.app()))
        .collect::<Result<_, _>>()?;
    // The postgres and mysql services' passwords derive from the
    // workspace's secret, which reaches the provisioning through its
    // environment.
    let vars: Vec<(String, Redacted)> = inputs
        .native
        .secret
        .iter()
        .filter(|_| spec.postgres.is_some() || spec.mysql.is_some())
        .map(|secret| (SECRET_VARIABLE.to_owned(), secret.hex()))
        .collect();
    let mut main = ProcessPlan::new(main_process()?, run);
    main.kind = ProcessKind::oneshot(false);
    main.ready_timeout = PROVISION_TIMEOUT;
    main.stop.grace = inputs.grace;
    main.env = vars.iter().map(|(variable, _)| variable.clone()).collect();
    // A new secret means new passwords, which the provisioning sets.
    if spec.postgres.is_some() || spec.mysql.is_some() {
        main.inputs = super::native::secret_input(inputs);
    }
    plan.processes = vec![main];
    Ok((plan, vars))
}
