//! Writing the compose file of an app: a service for each of its processes
//! with its user, mounts, ports and labels, and the volumes that they
//! mount.
//!
//! The file holds no value of a variable, as the docs of [`super`] say.

use std::collections::BTreeSet;
use std::path::Path;
use std::time::Duration;

use serde_json::{Map, Value, json};

use super::{
    SECRET_FILES, file_secrets, mounted, runnable, service, variables, volume_key, volume_keys,
};
use crate::engine::container::compose::{literal, variable_of};
use crate::engine::container::names::{Label, Labels, Scope};
use crate::engine::container::objects::stop_seconds;
use crate::engine::container::secrets::{ImageConfig, SECRETS_DIR, SECRETS_MODE, entrypoint};
use crate::error::{NotRunnable, PhaseError};
use crate::name::ProcessName;
use crate::plan::restart::{Restart, StopSignal};
use crate::plan::{AppPlan, ProcessPlan};
use crate::source::Source;

/// The extension field of a service that holds its process's
/// `secret_owner`, which Compose ignores, so that a new owner changes the
/// service's plan hash and `up` replaces its container.
const SECRET_OWNER_FIELD: &str = "x-phase-secret-owner";

/// The extension field of a service that holds its app's volume owner,
/// which Compose ignores, so that a new owner changes the plan hash of
/// each process that mounts a volume, and `up` replaces its container and
/// gives the volumes the new owner first. The field is absent when the
/// plan names no owner, so the hash of such a service is unchanged.
const VOLUME_OWNER_FIELD: &str = "x-phase-volume-owner";

/// The extension field of a service that lists its process's optional
/// variables, which Compose ignores, so that marking a variable optional
/// changes the service's plan hash. The field is absent when the process
/// has no optional variable, so the hash of such a service is unchanged.
const OPTIONAL_ENV_FIELD: &str = "x-phase-optional-env";

/// Returns Compose's name of `signal`.
const fn signal_name(signal: StopSignal) -> &'static str {
    match signal {
        StopSignal::Term => "SIGTERM",
        StopSignal::Int => "SIGINT",
        StopSignal::Quit => "SIGQUIT",
        StopSignal::Hup => "SIGHUP",
        StopSignal::Usr1 => "SIGUSR1",
        StopSignal::Usr2 => "SIGUSR2",
    }
}

/// Returns Docker's restart policy for `restart`, which the docs of
/// [`Restart`] state: `no` is `no`, `on-failure` is `on-failure`, or
/// `on-failure:N` with a maximum of `N`, and `always` is `unless-stopped`.
/// Docker's backoff replaces the plan's backoff, and the plan's maximum
/// does not apply to `always`.
fn restart_policy(restart: &Restart) -> String {
    match restart {
        Restart::No => "no".to_owned(),
        Restart::OnFailure(limits) => match limits.max {
            Some(max) => format!("on-failure:{max}"),
            None => "on-failure".to_owned(),
        },
        Restart::Always(_) => "unless-stopped".to_owned(),
    }
}

/// Returns a stop grace as Compose reads it, in the whole seconds that
/// `docker stop` takes: rounded up, and at least one second.
fn grace(grace: Duration) -> String {
    format!("{}s", stop_seconds(grace))
}

/// Returns `labels` as a map of a compose file, with each value as compose
/// file text, in which Compose interpolates nothing, so a label holds its
/// value as written.
fn compose_labels(labels: &Labels) -> Value {
    labels
        .iter()
        .map(|(key, value)| (key.to_owned(), Value::String(literal(value))))
        .collect()
}

/// Returns a path inside a container or on the host as compose file text,
/// in which Compose interpolates nothing.
fn path(path: &Path) -> String {
    literal(&path.to_string_lossy())
}

/// Returns the compose file of `app` in `scope`. It holds no value of a
/// variable, as the docs of [`super`] say.
///
/// A process that receives secrets as files starts through the wrapper,
/// which replaces the image's entrypoint, and Docker then drops the
/// image's command too. With `image_config`, the image's entrypoint and command
/// as Docker reports them, the service's command is what the container
/// would run without the wrapper. Without it, the service's command is the
/// plan's, which is the form that [`plan_hash`] hashes.
///
/// # Errors
///
/// Returns [`PhaseError::NotRunnable`] for an app that does not run from
/// an image, and the errors of [`objects`].
///
/// [`plan_hash`]: super::plan_hash
/// [`objects`]: super::objects
pub(crate) fn compose_file(
    scope: &Scope,
    app: &AppPlan,
    image_config: Option<&ImageConfig>,
) -> Result<Value, PhaseError> {
    compose_file_with(scope, app, image_config, None)
}

/// Returns the compose file of `app` in `scope` as the `docker compose up`
/// child of `process` reads it once its environment is resolved, with
/// `present` as the names of the environment's variables.
///
/// The service of `process` leaves out each optional variable that
/// `present` lacks, so the container does not receive it, and an empty
/// string never stands in for it. Each optional secret that `present`
/// lacks gets no file, and the wrapper does not wait for it. When no
/// secret file of the process is left, the service is the one of a process
/// without secret files: it has no tmpfs, no wrapper, no secrets label,
/// and its plan's restart policy. A required variable stays as it is,
/// because phase refuses an environment that lacks one before it gets
/// here. The other services stay as they are, and [`plan_hash`] hashes
/// the file of [`compose_file`], so the plan hash does not depend on which
/// optional variables have a value.
///
/// # Errors
///
/// Returns the errors of [`compose_file`].
///
/// [`plan_hash`]: super::plan_hash
pub(crate) fn for_environment(
    scope: &Scope,
    app: &AppPlan,
    image_config: Option<&ImageConfig>,
    process: &ProcessName,
    present: &BTreeSet<String>,
) -> Result<Value, PhaseError> {
    compose_file_with(scope, app, image_config, Some((process, present)))
}

/// Returns the names of the secrets of `process` that it receives as files
/// and that have a value: those of [`file_secrets`] without each optional
/// secret that `present` lacks. Without `present`, every one counts.
pub(crate) fn present_file_secrets<'p>(
    app: &'p AppPlan,
    process: &'p ProcessPlan,
    present: Option<&'p BTreeSet<String>>,
) -> impl Iterator<Item = &'p String> {
    file_secrets(app, process).filter(move |name| !is_absent(process, present, name))
}

/// Reports whether `name` is an optional variable of `process` that
/// `present` lacks.
fn is_absent(process: &ProcessPlan, present: Option<&BTreeSet<String>>, name: &str) -> bool {
    present.is_some_and(|present| process.optional_env.contains(name) && !present.contains(name))
}

/// Returns the compose file of [`compose_file`], with the service of the
/// process that `resolved` names as [`for_environment`] says.
fn compose_file_with(
    scope: &Scope,
    app: &AppPlan,
    image_config: Option<&ImageConfig>,
    resolved: Option<(&ProcessName, &BTreeSet<String>)>,
) -> Result<Value, PhaseError> {
    let Source::Image { image } = &app.source else {
        return Err(PhaseError::NotRunnable {
            app: app.name.clone(),
            reason: NotRunnable::ContainerWithoutImage,
        });
    };
    let mut services = Map::new();
    for (index, process) in app.processes.iter().enumerate() {
        runnable(app, process)?;
        let service = service(app, &process.name)?;
        let present = resolved
            .filter(|(name, _)| *name == &process.name)
            .map(|(_, present)| present);
        let environment: Map<String, Value> = variables(app, process)
            .enumerate()
            .filter(|(_, name)| !is_absent(process, present, name))
            .map(|(variable, name)| {
                (
                    name.clone(),
                    Value::String(format!("${{{}:-}}", variable_of(index, variable))),
                )
            })
            .collect();
        let ports: Vec<Value> = process
            .publish
            .iter()
            .filter_map(|(port, inside)| {
                app.ports
                    .get(port)
                    .map(|host| Value::String(format!("127.0.0.1:{host}:{inside}/tcp")))
            })
            .collect();
        let mut mounts = Vec::new();
        for (volume, target) in mounted(app, process) {
            let key = volume_key(volume);
            let mount = json!({"type": "volume", "source": key.as_str(), "target": path(target)});
            if !mounts.contains(&mount) {
                mounts.push(mount);
            }
        }
        let secrets: Vec<&String> = present_file_secrets(app, process, present).collect();
        if !secrets.is_empty() {
            mounts.push(json!({
                "type": "tmpfs",
                "target": SECRETS_DIR,
                "tmpfs": {"mode": SECRETS_MODE},
            }));
        }
        for mount in &app.container.mounts {
            mounts.push(json!({
                "type": "bind",
                "source": path(&mount.source),
                "target": path(&mount.target),
                "read_only": mount.read_only,
            }));
        }
        let mut definition = Map::new();
        definition.insert("image".to_owned(), Value::String(literal(image.as_str())));
        definition.insert(
            "container_name".to_owned(),
            Value::String(scope.container_name(&service).as_str().to_owned()),
        );
        definition.insert(
            "network_mode".to_owned(),
            Value::String("bridge".to_owned()),
        );
        let mut labels = scope.labels(Label::Container, service.as_str());
        if !secrets.is_empty() {
            labels.add(scope.identity().labels.key(Label::Secrets), SECRET_FILES);
        }
        definition.insert("labels".to_owned(), compose_labels(&labels));
        let command = match image_config {
            Some(image) if !secrets.is_empty() => image.argv(&process.run),
            _ => process.run.clone(),
        };
        if !secrets.is_empty() {
            if let Some(owner) = &process.secret_owner {
                definition.insert(SECRET_OWNER_FIELD.to_owned(), Value::String(literal(owner)));
            }
            definition.insert(
                "entrypoint".to_owned(),
                entrypoint(secrets.iter().copied()).into_iter().collect(),
            );
        }
        if !command.is_empty() {
            definition.insert(
                "command".to_owned(),
                command.iter().map(|argument| literal(argument)).collect(),
            );
        }
        if !process.optional_env.is_empty() {
            definition.insert(
                OPTIONAL_ENV_FIELD.to_owned(),
                process
                    .optional_env
                    .iter()
                    .map(|name| literal(name))
                    .collect(),
            );
        }
        if let Some(user) = &app.container.user {
            definition.insert("user".to_owned(), Value::String(literal(user)));
        }
        if let Some(owner) = app
            .container
            .owner
            .as_ref()
            .filter(|_| mounted(app, process).next().is_some())
        {
            definition.insert(VOLUME_OWNER_FIELD.to_owned(), Value::String(literal(owner)));
        }
        definition.insert("environment".to_owned(), Value::Object(environment));
        definition.insert("ports".to_owned(), Value::Array(ports));
        definition.insert("volumes".to_owned(), Value::Array(mounts));
        // Docker's restart empties the tmpfs, and phase is not there to
        // write the files again, so Docker never restarts a process that
        // receives secret files.
        let restart = if secrets.is_empty() {
            restart_policy(&process.restart)
        } else {
            "no".to_owned()
        };
        definition.insert("restart".to_owned(), Value::String(restart));
        definition.insert(
            "stop_signal".to_owned(),
            Value::String(signal_name(process.stop.signal).to_owned()),
        );
        definition.insert(
            "stop_grace_period".to_owned(),
            Value::String(grace(process.stop.grace)),
        );
        services.insert(service.as_str().to_owned(), Value::Object(definition));
    }
    let mut volumes = Map::new();
    for key in volume_keys(app) {
        volumes.insert(
            key.as_str().to_owned(),
            json!({"name": scope.volume_name(&key).as_str(), "external": true}),
        );
    }
    Ok(json!({"services": services, "volumes": volumes}))
}
