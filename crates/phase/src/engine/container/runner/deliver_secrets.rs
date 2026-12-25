//! Hands a container its secrets as files, and says why they did not arrive.
//! The container engine's `secrets` module holds the scripts that run inside
//! the container; this one reads the values, runs the scripts in order and
//! reads how each ended.

use std::collections::BTreeMap;
use std::io;
use std::time::Instant;

use crate::cancel::Cancel;
use crate::engine::container::ContainerError;
use crate::engine::container::app;
use crate::engine::container::command::{DOCKER_DEADLINE, check, secret_exec, write_secret};
use crate::engine::container::objects::{ContainerState, Inspected, reinspect};
use crate::engine::container::runner::left;
#[cfg(doc)]
use crate::engine::container::runner::rewrite::lost_secrets;
use crate::engine::container::secrets::{self, ImageConfig, SecretBytes};
use crate::env::AppliedEnvironment;
use crate::error::PhaseError;
use crate::plan::{AppPlan, ProcessPlan};

/// The values of the file secrets of a process, by secret name.
type NamedSecrets = Vec<(String, SecretBytes)>;

/// Returns the owner of the file secrets of `process` and their values,
/// or `None` when the process has no file secret with a value in
/// `environment`.
///
/// # Errors
///
/// Returns [`PhaseError::SecretOwnerUnknown`] when the owner would be
/// root, and [`PhaseError::ProcessUnstartable`] when `environment` cannot
/// write a value.
pub(super) fn delivered(
    app: &AppPlan,
    process: &ProcessPlan,
    image_config: Option<&ImageConfig>,
    environment: &dyn AppliedEnvironment,
) -> Result<Option<(String, NamedSecrets)>, PhaseError> {
    let Some(image) = image_config else {
        return Ok(None);
    };
    // A process whose every secret file is optional and absent starts as
    // one without secret files, so it needs no owner.
    let present = environment.names();
    if app::present_file_secrets(app, process, Some(&present))
        .next()
        .is_none()
    {
        return Ok(None);
    }
    let owner =
        secrets::owner(app, process, image).ok_or_else(|| PhaseError::SecretOwnerUnknown {
            app: app.name.clone(),
            process: process.name.clone(),
        })?;
    let values = secret_values(app, process, environment).map_err(|reason| {
        PhaseError::ProcessUnstartable {
            app: app.name.clone(),
            process: process.name.clone(),
            reason,
        }
    })?;
    Ok(Some((owner, values)))
}

/// The hint that ends the failure of a container that receives secret
/// files and whose image cannot run the wrapper.
const NO_SHELL_HINT: &str = "the image has no /bin/sh, which phase's wrapper for secret files needs, so set secret_delivery = \"env\" for this process";

/// Returns `error`, the failure of `docker compose up`, with
/// [`NO_SHELL_HINT`] added when the process receives secret files, as
/// `files` tells, and Docker could not find `/bin/sh` to run the wrapper.
pub(super) fn no_shell_hint(error: ContainerError, files: bool) -> ContainerError {
    match error {
        ContainerError::Failed {
            operation,
            service,
            message,
            cause,
            docker_line,
        } if files && message.contains("/bin/sh") => ContainerError::Failed {
            operation,
            service,
            message: format!("{message}; {NO_SHELL_HINT}"),
            cause,
            docker_line,
        },
        other @ (ContainerError::Missing { .. }
        | ContainerError::ComposeMissing { .. }
        | ContainerError::NoAddressPool { .. }
        | ContainerError::Unavailable { .. }
        | ContainerError::Failed { .. }
        | ContainerError::Cancelled { .. }
        | ContainerError::Foreign { .. }
        | ContainerError::Unreadable { .. }) => other,
    }
}

/// Returns the value of each secret of `process` of `app` that it
/// receives as a file, read from `environment` in name order. `up` reads
/// them before it removes the process's old container, so an environment
/// that cannot write a value leaves that container running. An optional
/// secret that the environment's names lack is absent: it has no value
/// here and gets no file, and [`lost_secrets`] names it so that a rewrite
/// removes its old file.
///
/// # Errors
///
/// Returns why the environment could not write a value, which names the
/// secret and holds no value.
pub(crate) fn secret_values(
    app: &AppPlan,
    process: &ProcessPlan,
    environment: &dyn AppliedEnvironment,
) -> Result<Vec<(String, SecretBytes)>, String> {
    let present = environment.names();
    app::present_file_secrets(app, process, Some(&present))
        .map(|name| {
            SecretBytes::of(environment, name)
                .map(|bytes| (name.clone(), bytes))
                .map_err(|error| {
                    #[expect(clippy::wildcard_enum_match_arm, reason = "std::io::ErrorKind is #[non_exhaustive], and stable Rust cannot name all of its variants")]
                    let message = match error.kind() {
                        io::ErrorKind::NotFound => {
                            format!("the environment source supplied no value for the secret {name}")
                        }
                        io::ErrorKind::Unsupported => format!(
                            "the environment source cannot write the value of the secret {name} to a file, so set secret_delivery = \"env\" for this process"
                        ),
                        kind => format!(
                            "the environment source failed to write the value of the secret {name}: {kind}"
                        ),
                    };
                    message
                })
        })
        .collect()
}

/// What [`write_secrets`] writes: the values of a process's secrets, from
/// [`secret_values`], the optional secrets whose files it removes, from
/// [`lost_secrets`], and the owner its files get.
pub(crate) struct Delivery<'a> {
    /// Each secret's name and value.
    pub(crate) values: Vec<(String, SecretBytes)>,
    /// The secrets whose files the commit removes, from [`lost_secrets`].
    /// Only a rewrite of a running container's files removes any; a start
    /// passes none, because a new container has no old file.
    pub(crate) removed: Vec<String>,
    /// The owner of the files, in the form that `chown` reads. Only the
    /// staging of a value uses it, so a delivery without values may leave
    /// it empty.
    pub(crate) owner: &'a str,
    /// The only environment of the `docker exec` that writes each secret,
    /// or `None` for the host program's whole environment.
    pub(crate) docker_environment: Option<&'a BTreeMap<String, String>>,
    /// Whether the write belongs to a start, whose wrapper waits for the
    /// files. A start's failed write explains itself with the wrapper's own
    /// line when the container has exited. A rewrite of a running
    /// container's files never reads that line, because the wrapper of a
    /// running container has long since started the app, and the app's own
    /// output could hold a line that looks like the wrapper's.
    pub(crate) starting: bool,
}

/// Writes the secret files of `delivery` into the container `inspected`,
/// until the deadline or the cancel flag of `until`.
///
/// It stages every secret first and renames the staged files over the
/// old ones only once all of them are staged, as the secrets module says.
/// A staging or a rename that fails removes the staged files, so the
/// container keeps its old set of files whole, apart from the files that
/// a failed rename already replaced. Writing again with fresh values
/// therefore rotates the secrets of a running container without
/// restarting it.
///
/// # Errors
///
/// Returns [`ContainerError::Failed`] when a staging or the renames fail,
/// or the container ended before its files were written,
/// [`ContainerError::Cancelled`], and the errors of checking that docker
/// answers. No error holds a value.
pub(crate) fn write_secrets(
    inspected: &Inspected,
    delivery: Delivery<'_>,
    until: (Instant, &Cancel),
) -> Result<(), ContainerError> {
    let id = inspected.container.id().as_str();
    let names: Vec<String> = delivery
        .values
        .iter()
        .map(|(name, _)| name.clone())
        .collect();
    let (deadline, cancel) = until;
    let delivery_starting = delivery.starting;
    let mut staged = Ok(());
    for (name, bytes) in delivery.values {
        staged = write_secret(
            &secrets::stage(id, &name, delivery.owner),
            bytes,
            delivery.docker_environment,
            (left(deadline), cancel),
        )
        .and_then(|status| {
            script_ended(inspected, "secret write", status, |code| match code {
                secrets::NO_LENGTH => Some(format!(
                    "the length of the secret {name} did not reach the stage script"
                )),
                secrets::SHORT_FEED => Some(format!(
                    "the secret {name} arrived with fewer or more bytes than its length"
                )),
                _ => None,
            })
        });
        if staged.is_err() {
            break;
        }
    }
    let removed = delivery.removed.join(", ");
    let committed = staged.and_then(|()| {
        let status = secret_exec(
            &secrets::commit(id, names.iter(), delivery.removed.iter()),
            None,
            delivery.docker_environment,
            "secret commit",
            (left(deadline), cancel),
        )?;
        script_ended(inspected, "secret commit", status, |code| {
            (code == secrets::REMOVAL_REMAINED).then(|| {
                format!(
                    "the file of one of the lapsed optional secrets {removed} could not be removed and remains in {}",
                    secrets::SECRETS_DIR
                )
            })
        })
    });
    committed.map_err(|error| {
        // The discard runs even after the caller cancelled, so it has a
        // cancel flag and a deadline of its own.
        let _ = secret_exec(
            &secrets::discard(id),
            None,
            delivery.docker_environment,
            "secret discard",
            (DOCKER_DEADLINE, &Cancel::new()),
        );
        if delivery_starting {
            ended_early(inspected, &names).unwrap_or(error)
        } else {
            error
        }
    })
}

/// The exit statuses that `docker exec` gives when it cannot run the
/// process itself: 125 when Docker's own run fails, 126 when the process
/// cannot be invoked, and 127 when it is not found.
const EXEC_OWN_STATUSES: [i32; 3] = [125, 126, 127];

/// Returns `Ok` when the `docker exec` of a secret script for `operation`
/// on the container `inspected` exited with `status` 0, and its failure
/// otherwise.
///
/// The failure's message is phase's own sentence, chosen from the exit
/// status and from Docker's view of the container afterwards, and never
/// from what the exec printed, which [`secret_exec`] discards. `own` gives
/// the sentence for a status that the script itself exits with, such as
/// [`secrets::SHORT_FEED`]. A status of `docker exec` itself, one of
/// [`EXEC_OWN_STATUSES`], says that Docker could not run the script. Any
/// other status, such as 1, may be the script's or Docker's, so phase
/// inspects the container: one that Docker no longer has, or that no
/// longer runs, explains the failure, and otherwise the message names the
/// status.
///
/// # Errors
///
/// Returns the errors of checking that docker answers, and
/// [`ContainerError::Failed`] for any status other than 0.
fn script_ended(
    inspected: &Inspected,
    operation: &'static str,
    status: std::process::ExitStatus,
    own: impl Fn(i32) -> Option<String>,
) -> Result<(), ContainerError> {
    if status.success() {
        return Ok(());
    }
    check()?;
    let code = status.code();
    let message = match code.and_then(&own) {
        Some(said) => said,
        None => match code {
            Some(code) if EXEC_OWN_STATUSES.contains(&code) => {
                format!("docker exec could not run the script and exited with status {code}")
            }
            _ => match reinspect(&inspected.container) {
                Ok(None) => "docker no longer has the container".to_owned(),
                Ok(Some(fresh)) if !fresh.state.runs() => {
                    "the container stopped before the script finished".to_owned()
                }
                _ => code.map_or_else(
                    || "a signal ended the script".to_owned(),
                    |code| format!("the script exited with status {code}"),
                ),
            },
        },
    };
    Err(ContainerError::failed(
        operation,
        Some(inspected.container.service().as_str()),
        message,
    ))
}

/// Returns the failure of a container `inspected` that ended before its
/// secret files were written, which explains a start's write that failed:
/// phase's own sentence for the wrapper's status [`secrets::WRAPPER_FAILED`],
/// which names the secrets of `names`, and [`NO_SHELL_HINT`] when Docker
/// could not run the wrapper. It returns `None` when the container still
/// runs. Only a start calls it, as [`Delivery::starting`] says.
///
/// The message never holds a line of the container's log. The wrapper
/// runs under the image's own `/bin/sh`, and some secret files may already
/// be written when it exits, so a hostile shell could print a value in a
/// line that looks like the wrapper's.
fn ended_early(inspected: &Inspected, names: &[String]) -> Option<ContainerError> {
    let fresh = reinspect(&inspected.container).ok()??;
    let ContainerState::Exited(code) = fresh.state else {
        return None;
    };
    Some(ContainerError::failed(
        "secret write",
        Some(inspected.container.service().as_str()),
        ended_message(code, names),
    ))
}

/// Returns phase's sentence for a container that exited with `code` before
/// the secret files of `names` were written.
pub(super) fn ended_message(code: i32, names: &[String]) -> String {
    match code {
        secrets::NO_SHELL => format!("the container exited with status {code}; {NO_SHELL_HINT}"),
        secrets::WRAPPER_FAILED => format!(
            "the container exited with status {code} before its secrets were written: its wrapper gave up waiting for the secret files {}, or the image has no sleep program or no command to run",
            names.join(", ")
        ),
        code => format!("the container exited with status {code} before its secrets were written"),
    }
}
