//! Writes the secret files of a running container again.
//!
//! `rewrite` writes the secret files of a container that `running`
//! reported, from a fresh environment of its process, as [`write_secrets`]
//! does, and removes the file of each optional secret that lost its value,
//! as [`lost_secrets`] names them. It inspects the container first and
//! resolves nothing for a process without secret files, or for a
//! container that no longer runs as planned, which `up` replaces. The
//! files keep the owner that the container was created with, read from
//! its own user, so a tag that has moved to another image changes
//! nothing. A container whose labels lack the secrets label started while
//! every one of its secrets was optional and absent, so it has no tmpfs and
//! no wrapper. When its fresh environment has a value for a secret,
//! `rewrite` reports that the container must be replaced, and `up` asks
//! `start` to replace it. A rewrite that fails while the container still
//! runs reports why, and the container keeps its earlier files.

use crate::engine::container::app;
use crate::engine::container::names;
use crate::engine::container::objects::{ContainerState, Inspected, inspect_id, reinspect};
use crate::engine::container::runner::deliver_secrets::{Delivery, secret_values, write_secrets};
use crate::engine::container::runner::{ComposeRunner, docker_error};
use crate::engine::container::{ContainerError, secrets};
use crate::engine::containers::{ContainerRewrite, Rewritten};
use crate::env::AppliedEnvironment;
use crate::error::PhaseError;
use crate::plan::{AppPlan, ProcessPlan};
use crate::record::DockerCause;
use crate::source::Source;

/// Returns the optional secrets of `process` of `app` that it receives as
/// files and that `environment` has no value for, in name order. A rewrite
/// of a running container's files, which each `up` makes, removes their
/// files, so a secret that lost its value keeps no old one. Only a rewrite
/// uses it: a start makes a new container, which has no old file.
pub(crate) fn lost_secrets(
    app: &AppPlan,
    process: &ProcessPlan,
    environment: &dyn AppliedEnvironment,
) -> Vec<String> {
    let present = environment.names();
    app::file_secrets(app, process)
        .filter(|name| process.optional_env.contains(*name) && !present.contains(*name))
        .cloned()
        .collect()
}

/// Reports whether `error` says that Docker itself could not be reached
/// or did not answer in time: no `docker` program, a daemon that does not
/// answer, or a command that missed its deadline. A rewrite reports such a
/// failure as a failure of `up`, because phase cannot tell what the
/// container holds, and keeps a refusal as a note.
fn unreachable(error: &ContainerError) -> bool {
    matches!(
        error.cause(),
        DockerCause::DockerMissing | DockerCause::DaemonUnavailable | DockerCause::TimedOut
    )
}

/// Reports whether the container `inspected` still runs as it was
/// started: it is running, and Docker has not restarted it when it has
/// secret files, because the restart emptied its tmpfs. `running` judges a
/// container the same way.
fn runs_as_planned(inspected: &Inspected) -> bool {
    inspected.state == ContainerState::Running && !(inspected.files && inspected.restarts > 0)
}

impl ComposeRunner {
    /// Writes the secret files of the container of `rewrite` again, or says
    /// why `up` must replace it or keeps it as it is, as the module docs say.
    pub(super) fn rewrite_files(
        &self,
        rewrite: &ContainerRewrite<'_>,
    ) -> Result<Rewritten, PhaseError> {
        let app = rewrite.app;
        let Some(process) = app
            .processes
            .iter()
            .find(|process| process.name == rewrite.entry.process)
        else {
            return Ok(Rewritten::NoFiles);
        };
        let scope = self.scope(rewrite.workspace, &app.name);
        // A start writes secret files only into a container of an image.
        if !matches!(app.source, Source::Image { .. })
            || app::file_secrets(app, process).next().is_none()
        {
            // A process without secret files is compared with a fresh
            // environment. One that cannot be resolved makes `up` replace
            // the container, and the start then reports the resolver's
            // error and leaves the old container running.
            let Ok(environment) =
                crate::env::resolve_required(rewrite.env, &app.name, process, rewrite.deadline)
            else {
                return Ok(Rewritten::Replace);
            };
            return Ok(
                match self.planned_hash(&scope, app, process, environment.as_ref()) {
                    Ok(planned) if rewrite.entry.plan_hash.as_ref() == Some(&planned) => {
                        Rewritten::NoFiles
                    }
                    Ok(_) => Rewritten::Replace,
                    Err(error @ PhaseError::StateUnwritable { .. }) => return Err(error),
                    Err(_) => Rewritten::Replace,
                },
            );
        }
        let (Ok(service), Some(Ok(id))) = (
            names::ServiceName::new(process.name.as_str()),
            rewrite
                .entry
                .id
                .as_ref()
                .map(|id| names::ContainerId::new(id.as_str())),
        ) else {
            return Ok(Rewritten::Replace);
        };
        let inspected = match inspect_id(&scope, &service, &id) {
            Ok(Some(inspected)) => inspected,
            // A container that is gone, or no longer carries the app's
            // labels, is not the one the record names, so `up` replaces it.
            Ok(None) | Err(ContainerError::Foreign { .. }) => return Ok(Rewritten::Replace),
            Err(error) if unreachable(&error) => return Err(docker_error(&error)),
            Err(error) => {
                return Ok(Rewritten::Kept {
                    reason: error.to_string(),
                });
            }
        };
        if !runs_as_planned(&inspected) {
            return Ok(Rewritten::Replace);
        }
        let environment =
            match crate::env::resolve_required(rewrite.env, &app.name, process, rewrite.deadline) {
                Ok(environment) => environment,
                Err(source) => {
                    return Ok(Rewritten::Kept {
                        reason: source.to_string(),
                    });
                }
            };
        // A container that phase started from another plan of its
        // process, or with other values of its variables that are not
        // secrets, is not the one that the plan asks for, so `up` replaces
        // it before it writes any file.
        match self.planned_hash(&scope, app, process, environment.as_ref()) {
            Ok(planned) if rewrite.entry.plan_hash.as_ref() == Some(&planned) => {}
            Ok(_) => return Ok(Rewritten::Replace),
            Err(error @ PhaseError::StateUnwritable { .. }) => return Err(error),
            Err(error) => {
                return Ok(Rewritten::Kept {
                    reason: error.to_string(),
                });
            }
        }
        let present = environment.names();
        let has_values = app::present_file_secrets(app, process, Some(&present))
            .next()
            .is_some();
        // A container that started while every secret was optional and
        // absent has no tmpfs and no wrapper, so it can receive a file
        // only as a new container.
        if !inspected.files {
            return Ok(if has_values {
                Rewritten::Replace
            } else {
                Rewritten::NoFiles
            });
        }
        let values = match secret_values(app, process, environment.as_ref()) {
            Ok(values) => values,
            Err(reason) => return Ok(Rewritten::Kept { reason }),
        };
        // The files keep the owner that the container was created with,
        // whatever image its tag names now.
        let owner = if values.is_empty() {
            String::new()
        } else {
            match secrets::container_owner(process, &inspected.user) {
                Some(owner) => owner,
                None => {
                    return Ok(Rewritten::Kept {
                        reason: "the container runs as root and the plan names no secret_owner, so the files would belong to root".to_owned(),
                    });
                }
            }
        };
        let removed = lost_secrets(app, process, environment.as_ref());
        drop(environment);
        let written = Rewritten::Written {
            files: values.len(),
            removed: removed.len(),
        };
        if values.is_empty() && removed.is_empty() {
            return Ok(written);
        }
        match write_secrets(
            &inspected,
            Delivery {
                values,
                removed,
                owner: &owner,
                docker_environment: self.docker_environment.as_ref(),
                starting: false,
            },
            (rewrite.deadline, rewrite.cancel),
        ) {
            Ok(()) => Ok(written),
            Err(error @ ContainerError::Cancelled { .. }) => Err(docker_error(&error)),
            Err(error) if unreachable(&error) => Err(docker_error(&error)),
            // A container that ended during the write must be replaced.
            Err(error) => match reinspect(&inspected.container) {
                Ok(None) => Ok(Rewritten::Replace),
                Ok(Some(fresh)) if !runs_as_planned(&fresh) => Ok(Rewritten::Replace),
                Err(fresh) if unreachable(&fresh) => Err(docker_error(&fresh)),
                Ok(Some(_)) | Err(_) => Ok(Rewritten::Kept {
                    reason: error.to_string(),
                }),
            },
        }
    }
}
