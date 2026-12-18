//! The hints of refused binds and of renamed docker volumes, which name
//! the commands that repair them.

use crumbkit::{Call, Recovery, Then};

use super::COPY_IMAGE;
use crate::command;

/// Returns the start of the recovery of binds whose variables are
/// `variables`, one per bind: `change the bind of <variable> in the
/// starmap file` for one bind, and `change the binds of <variables> in
/// their starmap files` for several, naming each variable once, because
/// several processes can bind a variable of the same name.
pub(super) fn change_binds(variables: &[&str]) -> String {
    let mut named: Vec<&str> = Vec::new();
    for variable in variables {
        if !named.contains(variable) {
            named.push(variable);
        }
    }
    if variables.len() == 1 {
        format!("change the bind of {} in the starmap file", joined(&named))
    } else {
        format!(
            "change the binds of {} in their starmap files",
            joined(&named)
        )
    }
}

/// Returns `names` joined as a person writes a list: `A`, `A and B`, or
/// `A, B and C`.
pub(super) fn joined(names: &[&str]) -> String {
    match names.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        Some((last, _)) => (*last).to_owned(),
        None => String::new(),
    }
}

/// Returns the hint of renamed docker volumes, one `(old, new, labels)`
/// per volume: the steps that keep each old volume's data in the volume
/// that the container mounts after the add, each set of steps named once,
/// then the retry. When a label or a name holds a character that no command
/// line prints, the hint names that volume's steps in words.
pub(crate) fn volumes_renamed(volumes: &[(&str, &str, &[String])]) -> String {
    let mut steps: Vec<String> = Vec::new();
    let mut printed = true;
    for (old, new, labels) in volumes {
        let step = volume_copy(old, new, labels).unwrap_or_else(|| {
            printed = false;
            "create a new Docker volume, copy the data into it, then remove the old volume"
                .to_owned()
        });
        if !steps.contains(&step) {
            steps.push(step);
        }
    }
    let steps = steps.join("; ");
    if printed {
        format!(
            "to keep the data of each old volume in the volume that the container mounts after the add, {steps}, and run `mxv add` again; to drop the data instead, only delete the old volumes"
        )
    } else {
        format!(
            "to keep each old volume's data in the volume that the container mounts after the add, {steps}; run `mxv add` again. To drop the data instead, delete the old volumes."
        )
    }
}

/// Returns the docker commands that copy the data of the docker volume
/// `old` into the volume `new`, which has the labels `labels`, and delete
/// `old`, or `None` when a label or a name holds a character that no
/// command line prints.
pub(crate) fn volume_copy(old: &str, new: &str, labels: &[String]) -> Option<String> {
    let mut create: Vec<&dyn command::Word> = vec![&"volume", &"create"];
    for label in labels {
        create.extend([&"--label" as &dyn command::Word, label]);
    }
    create.extend([&"--" as &dyn command::Word, &new]);
    let (from, to) = (format!("{old}:/from"), format!("{new}:/to"));
    let copy: [&dyn command::Word; 11] = [
        &"run",
        &"--rm",
        &"-v",
        &from,
        &"-v",
        &to,
        &COPY_IMAGE,
        &"cp",
        &"-a",
        &"/from/.",
        &"/to/",
    ];
    let create = command::line("docker", &create)?;
    let copy = command::line("docker", &copy)?;
    Some(format!(
        "copy it with `{create}` and `{copy}` and `{}`",
        command::line("docker", &[&"volume", &"rm", &old]).unwrap_or_default()
    ))
}

/// Returns the words of `mxv add` that adds the repository `origin` to
/// `workspace`.
pub(super) fn add_words(workspace: &str, origin: &str) -> Vec<String> {
    ["add", "-w", workspace, "--repo", origin]
        .into_iter()
        .map(str::to_owned)
        .collect()
}

/// Returns the hint that tells the person to change the binds of
/// `variables`, one per bind, and how a bind names a unit and a port.
pub(super) fn change_binds_hint(variables: &[&str], workspace: &str) -> String {
    format!(
        "{} to name a unit as `<unit>` for the process's own checkout or `<checkout>/<unit>` for another checkout, and one of its ports by its own manifest's name, or leave out `port` to name the port the unit listens on; `mxv status -w {workspace}` lists the units and `mxv show {workspace}` lists the checkouts and ports",
        change_binds(variables)
    )
}

/// A refused bind as its recovery sees it: the variable, and the origin of
/// the repository that its need names when the workspace has no checkout
/// of it.
pub(super) type BindRepo<'a> = (&'a str, Option<String>);

/// Returns the recovery of refused binds of `workspace`. With no origin it
/// is the hint to change the binds. Otherwise it runs `mxv add` for each
/// origin, once: `mxv add` takes one repository, so the recovery runs it
/// for the last origin that a command line prints, after a repair that
/// changes the binds that name no missing repository and adds the other
/// origins. With no such origin, the recovery is a hint that names each
/// step. No origin holds a password, because a need whose repo holds one
/// is refused.
pub(super) fn binds_recovery(workspace: &str, binds: &[BindRepo<'_>]) -> Recovery {
    let mut origins: Vec<&str> = Vec::new();
    for (_, repo) in binds {
        let Some(origin) = repo.as_deref() else {
            continue;
        };
        if !origins.contains(&origin) {
            origins.push(origin);
        }
    }
    let others: Vec<&str> = binds
        .iter()
        .filter(|(_, repo)| repo.is_none())
        .map(|(variable, _)| *variable)
        .collect();
    if origins.is_empty() {
        return Recovery::hint(change_binds_hint(&others, workspace));
    }
    let line = |origin: &str| {
        let words = add_words(workspace, origin);
        let words: Vec<&dyn command::Word> = words.iter().map(|word| word as _).collect();
        command::line("mxv", &words)
    };
    let last = origins
        .iter()
        .rposition(|origin| line(origin).is_some())
        .map(|at| origins.remove(at));
    let mut repairs: Vec<String> = Vec::new();
    if !others.is_empty() {
        repairs.push(format!("{}, as each cause names", change_binds(&others)));
    }
    repairs.extend(origins.iter().map(|origin| {
        let instead = format!("mxv add with the origin {}", command::named(origin));
        format!("run {}", command::pasted(line(origin), &instead))
    }));
    match last {
        None => Recovery::hint(repairs.join("; then ")),
        Some(last) if repairs.is_empty() => Recovery::Run(Call::typed(add_words(workspace, last))),
        Some(last) => Recovery::after(
            repairs.join("; then "),
            Then::Run(Call::typed(add_words(workspace, last))),
        ),
    }
}
