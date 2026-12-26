//! Running the helper container that sets a volume's owner, or that runs
//! `id` in an app's image, and removing the helpers that a run of phase
//! left behind. The docs of [`super`] say what a helper may do.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::time::Instant;

use crate::cancel::Cancel;
use crate::clock::now;
use crate::engine::container::ContainerError;
use crate::engine::container::command::{
    DOCKER, DOCKER_DEADLINE, check_with, quick_with, run_program_until,
};
use crate::engine::container::names::{
    ContainerId, Identity, Label, Scope, VOLUME_OWNER_ROLE, VolumeKey,
};
use crate::name::AppName;
use crate::record::run::VolumeOwner;

/// The image of the helper that sets a volume's owner: busybox 1.37.0,
/// pinned by the digest of its multi-platform index on Docker Hub, so a
/// moved tag cannot change what runs as root with a workspace's volume.
///
/// To update it, run `docker buildx imagetools inspect busybox:<version>`
/// and copy the `Digest:` line of the index, then pull the image by that
/// digest and run the volume-owner tests. CI pulls the same image by
/// digest in `.github/workflows/ci.yml`, so keep the two in step.
pub(crate) const HELPER_IMAGE: &str =
    "busybox@sha256:a7dbc319b1438115a207e11930dc4bb3e643dcb3ec0bdd694bb36cd8fad289ec";

/// The path inside the chown helper at which it mounts its volume.
const MOUNT: &str = "/volume";

/// Returns the arguments of the `docker create` of a helper of `scope`
/// that runs `entrypoint` with `args` in `image` as `user`, under the
/// helpers' restrictions, with `capability` added back and `volume`
/// mounted when they are given.
fn create_args(
    labels: BTreeMap<String, String>,
    user: &str,
    capability: Option<&str>,
    volume: Option<String>,
    entrypoint: &str,
    image: &str,
    args: &[&str],
) -> Vec<String> {
    let mut argv: Vec<String> = ["create", "--pull", "never"]
        .into_iter()
        .map(str::to_owned)
        .collect();
    for (label, value) in labels {
        argv.push("--label".to_owned());
        argv.push(format!("{label}={value}"));
    }
    argv.extend(
        ["--network", "none", "--cap-drop", "ALL"]
            .into_iter()
            .map(str::to_owned),
    );
    if let Some(capability) = capability {
        argv.extend(["--cap-add".to_owned(), capability.to_owned()]);
    }
    argv.extend(
        [
            "--security-opt",
            "no-new-privileges",
            "--read-only",
            "--user",
            user,
        ]
        .into_iter()
        .map(str::to_owned),
    );
    if let Some(volume) = volume {
        argv.extend(["--volume".to_owned(), volume]);
    }
    argv.extend(
        ["--entrypoint", entrypoint, "--", image]
            .into_iter()
            .map(str::to_owned),
    );
    argv.extend(args.iter().map(|arg| (*arg).to_owned()));
    argv
}

/// Returns the arguments of the `docker create` of the helper that gives
/// the root directory of the volume `key` of `scope` to `owner`.
pub(crate) fn chown_args(scope: &Scope, key: &VolumeKey, owner: &VolumeOwner) -> Vec<String> {
    let owner = owner.to_string();
    create_args(
        scope.helper_labels(Some(key)),
        "0:0",
        Some("CHOWN"),
        Some(format!("{}:{MOUNT}", scope.volume_name(key))),
        "chown",
        HELPER_IMAGE,
        &[&owner, MOUNT],
    )
}

/// Returns the arguments of the `docker create` of the helper that runs
/// `id <flag>` in `image` as `user`, for an app of `scope`.
pub(crate) fn id_args(scope: &Scope, image: &str, user: &str, flag: &str) -> Vec<String> {
    create_args(
        scope.helper_labels(None),
        user,
        None,
        None,
        "id",
        image,
        &[flag],
    )
}

/// Reports whether `labels`, as the JSON that `docker container inspect`
/// prints, name a volume-owner helper of the workspace `identity`, and of
/// `app` when `app` is given. Each value must equal the expected one
/// exactly.
pub(crate) fn helper_of(identity: &Identity, app: Option<&AppName>, labels: &str) -> bool {
    let Some(labels) = serde_json::from_str::<Option<BTreeMap<String, String>>>(labels)
        .ok()
        .flatten()
    else {
        return false;
    };
    let is = |key: &str, value: &str| labels.get(key).is_some_and(|found| found == value);
    identity.names(&labels)
        && is(&identity.labels.key(Label::Role), VOLUME_OWNER_ROLE)
        && app.is_none_or(|app| is(&identity.labels.key(Label::App), app.as_str()))
}

/// How a helper ended.
pub(super) struct Ran {
    /// The helper's exit status, as `docker wait` printed it.
    pub(super) status: i64,
    /// What the helper wrote to its standard output, when the caller asked
    /// for it and the helper exited with status 0.
    pub(super) stdout: Option<String>,
}

/// Creates a helper with the `docker create` arguments `args`, starts it,
/// waits until it exits or until `deadline` or `cancel`, reads its
/// standard output when `read_stdout` asks for it, and removes it. The
/// helper is removed however the steps after its creation end.
pub(super) fn run_helper(
    args: &[String],
    read_stdout: bool,
    deadline: Instant,
    cancel: &Cancel,
) -> Result<Ran, ContainerError> {
    let created = quick_with(DOCKER.as_ref(), args, "volume owner create")?
        .checked("volume owner create", None)?;
    let id = ContainerId::new(created.trim()).map_err(|_| {
        ContainerError::unexpected(
            "volume owner create",
            None,
            "docker printed a container id that is not 64 hex digits",
        )
    })?;
    let ran = run_created(&id, read_stdout, deadline, cancel);
    let removed = remove_helper(DOCKER.as_ref(), &id);
    let ran = ran?;
    removed?;
    Ok(ran)
}

/// Starts the created helper `id` and waits for it, as [`run_helper`]
/// says.
fn run_created(
    id: &ContainerId,
    read_stdout: bool,
    deadline: Instant,
    cancel: &Cancel,
) -> Result<Ran, ContainerError> {
    let program: &OsStr = DOCKER.as_ref();
    quick_with(program, ["start", "--", id.as_str()], "volume owner start")?
        .checked("volume owner start", None)?;
    let wait = deadline
        .saturating_duration_since(now())
        .min(DOCKER_DEADLINE);
    let printed = run_program_until(
        program,
        ["wait", "--", id.as_str()],
        "volume owner wait",
        wait,
        cancel,
    )?
    .checked("volume owner wait", None)?;
    let status = printed.trim().parse::<i64>().map_err(|_| {
        ContainerError::unexpected(
            "volume owner wait",
            None,
            "docker wait printed no exit status",
        )
    })?;
    let stdout = if read_stdout && status == 0 {
        Some(helper_stdout(id)?)
    } else {
        None
    };
    Ok(Ran { status, stdout })
}

/// Returns what the exited helper `id` wrote to its standard output.
/// `docker logs` passes on what the helper wrote to its standard error
/// too, so phase reads none of it, and a failure says only how `docker
/// logs` exited.
fn helper_stdout(id: &ContainerId) -> Result<String, ContainerError> {
    let program: &OsStr = DOCKER.as_ref();
    let finished = quick_with(program, ["logs", "--", id.as_str()], "volume owner logs")?;
    if finished.status.success() {
        return Ok(finished.stdout);
    }
    check_with(program)?;
    let status = finished
        .status
        .code()
        .map_or_else(|| "a signal".to_owned(), |code| format!("status {code}"));
    Err(ContainerError::unexpected(
        "volume owner logs",
        None,
        format!("docker logs of the volume-owner helper exited with {status}"),
    ))
}

/// Removes the helper `id` with the `docker` program `program`, and the
/// anonymous volumes that Docker made for it. A helper that Docker no
/// longer has counts as removed.
fn remove_helper(program: &OsStr, id: &ContainerId) -> Result<(), ContainerError> {
    let finished = quick_with(
        program,
        ["rm", "--force", "--volumes", "--", id.as_str()],
        "volume owner rm",
    )?;
    if finished.missing() {
        return Ok(());
    }
    finished.checked_with(program, "volume owner rm", None)?;
    Ok(())
}

/// Gives the root directory of the volume `key` of `scope` to `owner`,
/// whatever owner it has now, with a helper that must finish before `deadline`, unless `cancel` ends
/// it first.
///
/// # Errors
///
/// Returns the errors of the docker commands, and
/// [`ContainerError::Failed`] when `chown` exits with a status other than
/// 0, which the message gives.
pub(crate) fn set_owner(
    scope: &Scope,
    key: &VolumeKey,
    owner: &VolumeOwner,
    deadline: Instant,
    cancel: &Cancel,
) -> Result<(), ContainerError> {
    let ran = run_helper(&chown_args(scope, key, owner), false, deadline, cancel)?;
    if ran.status == 0 {
        return Ok(());
    }
    Err(ContainerError::unexpected(
        "volume owner",
        None,
        format!(
            "the helper that gives the volume {} to {owner} exited with status {}",
            scope.volume_name(key),
            ran.status
        ),
    ))
}

/// Removes every volume-owner helper of the workspace `identity`, or of
/// its app `app` when it is given, that the `docker` program `program`
/// finds by its labels. A helper that Docker no longer has is skipped.
///
/// # Errors
///
/// Returns the errors of the docker commands.
pub(crate) fn remove_helpers_with(
    program: &OsStr,
    identity: &Identity,
    app: Option<&AppName>,
) -> Result<(), ContainerError> {
    let listed = quick_with(
        program,
        [
            "container",
            "ls",
            "--all",
            "--quiet",
            "--no-trunc",
            "--filter",
            &format!(
                "label={}={}",
                identity.labels.key(Label::WorkspaceId),
                identity.id
            ),
            "--filter",
            &format!(
                "label={}={VOLUME_OWNER_ROLE}",
                identity.labels.key(Label::Role)
            ),
        ],
        "container ls",
    )?
    .checked_with(program, "container ls", None)?;
    for line in listed.lines() {
        let Ok(id) = ContainerId::new(line.trim()) else {
            continue;
        };
        let inspected = quick_with(
            program,
            [
                "container",
                "inspect",
                "--format",
                "{{json .Config.Labels}}",
                "--",
                id.as_str(),
            ],
            "container inspect",
        )?;
        if inspected.missing() {
            continue;
        }
        let labels = inspected.checked_with(program, "container inspect", None)?;
        if helper_of(identity, app, labels.trim()) {
            remove_helper(program, &id)?;
        }
    }
    Ok(())
}

/// Removes the volume-owner helpers of the workspace `identity`, or of its
/// app `app`, with the `docker` program on `PATH`, as
/// [`remove_helpers_with`] does.
///
/// # Errors
///
/// Returns the errors of [`remove_helpers_with`].
pub(crate) fn remove_helpers(
    identity: &Identity,
    app: Option<&AppName>,
) -> Result<(), ContainerError> {
    remove_helpers_with(DOCKER.as_ref(), identity, app)
}
