//! The next steps of refused binds and of renamed docker volumes, which name
//! the commands that repair them.

use std::path::{Path, PathBuf};

use crumbkit::{Call, Recovery, Then};
use multiverse::{RenamedVolume, RepoOrigin};

use crate::command;
use crate::failures::add::Given;
use crate::failures::steps::{Steps, retry_after};

/// The image whose `cp` copies a volume's data into another, pinned by tag.
const COPY_IMAGE: &str = "busybox:1.37.0";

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
pub(crate) fn joined(names: &[&str]) -> String {
    match names.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        Some((last, _)) => (*last).to_owned(),
        None => String::new(),
    }
}

/// Returns the steps of an `mxv add` that `volumes` stop, each the old and
/// new docker name of one volume and the labels of the new one: the copy of
/// each old volume's data into the volume that the container mounts after the
/// add, and then the add, `given`, for a person who deletes the old volumes.
/// mxv refuses the add while an old volume is there. A volume whose name or
/// label no command line prints gets its steps in words.
pub(crate) fn volumes_renamed(volumes: &[RenamedVolume], given: &Given) -> Steps {
    let mut copies: Vec<String> = Vec::new();
    let mut deletions: Vec<String> = Vec::new();
    for volume in volumes {
        let copy = volume_copy(volume).unwrap_or_else(|| {
            "a new docker volume with the labels that docker compose gives it, and a copy of the data".to_owned()
        });
        let deletion = command::line("docker", &[&"volume", &"rm", &volume.old]).map_or_else(
            || "docker, by its name in this error".to_owned(),
            |line| format!("`{line}`"),
        );
        for (steps, step) in [(&mut copies, copy), (&mut deletions, deletion)] {
            if !steps.contains(&step) {
                steps.push(step);
            }
        }
    }
    Steps::from(Recovery::hint(format!(
        "keep the data of each old volume in the volume that the container mounts after the add, with {}; the old volumes stay as they are",
        copies.join("; ")
    )))
    .or(Recovery::after(
        format!(
            "check that each new volume holds the data that you need, and delete each old volume with {}, because the add waits until they are gone, and their data goes with them",
            deletions.join(" and ")
        ),
        Then::Terminal(given.again()),
    ))
}

/// Returns the docker commands that copy the data of the old docker volume
/// of `volume` into the new one with its labels, or `None` when a label or a
/// name holds a character that no command line prints.
pub(crate) fn volume_copy(volume: &RenamedVolume) -> Option<String> {
    let mut create: Vec<&dyn command::Word> = vec![&"volume", &"create"];
    for label in &volume.labels {
        create.extend([&"--label" as &dyn command::Word, label]);
    }
    create.extend([&"--" as &dyn command::Word, &volume.new]);
    let (from, to) = (
        format!("{}:/from", volume.old),
        format!("{}:/to", volume.new),
    );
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
    Some(format!("`{create}` and `{copy}`"))
}

/// A refused bind as its recovery sees it: the variable, and the repository
/// that its need names when the workspace has no checkout of it.
pub(super) type BindRepo<'a> = (&'a str, Option<Missing>);

/// The origin of a repository that a need names and the workspace lacks.
#[derive(Clone, Debug)]
pub(super) struct Missing {
    /// The origin as the need gives it.
    pub(super) given: String,
    /// Its short form, or `None` when it has none, or when the need names an
    /// SSH user other than `git`. mxv fetches a short form as `git` when the
    /// mirror records no address, and only `mxv add --needed` says that the
    /// address is missing.
    pub(super) short: Option<String>,
    /// The path of its mirror below the mirror directory, which is the same
    /// for each spelling of the repository.
    pub(super) key: PathBuf,
}

impl Missing {
    /// Returns the repository of the need whose `repo` is `origin`.
    pub(super) fn of(origin: &RepoOrigin) -> Self {
        Self {
            given: origin.to_string(),
            short: origin.short_form().filter(|_| !origin.names_another_user()),
            key: origin.mirror_in(Path::new("")),
        }
    }
}

/// Returns the steps of refused binds of `workspace`. With no origin they
/// change the binds. Otherwise they add the repositories, after a repair of
/// the binds that name no missing one. `mxv add --repo` adds one repository by
/// the short form that a command line prints. When its need gives a URL,
/// `mxv add --needed` is the second step, for a host that only that URL
/// reaches. `mxv add --needed` alone adds several repositories, or one that a
/// need gives without a short form: the repository of every need that a
/// variable requires, which each refused need of a checkout's own file is.
pub(super) fn binds_steps(workspace: &str, binds: &[BindRepo<'_>]) -> Steps {
    let mut missing: Vec<&Missing> = binds.iter().filter_map(|(_, repo)| repo.as_ref()).collect();
    // The first of one repository stays, so a need without a short form
    // decides.
    missing.sort_unstable_by_key(|repo| (&repo.key, repo.short.is_some(), &repo.given));
    let spelled = missing
        .iter()
        .any(|repo| repo.short.as_deref() != Some(repo.given.as_str()));
    missing.dedup_by_key(|repo| &repo.key);
    let others: Vec<&str> = binds
        .iter()
        .filter(|(_, repo)| repo.is_none())
        .map(|(variable, _)| *variable)
        .collect();
    let add = || Call::new(&["add"]).value("workspace", workspace);
    let step = |add: Call| {
        if others.is_empty() {
            return Recovery::Run(add);
        }
        Recovery::after(
            format!("{}, as each cause names", change_binds(&others)),
            Then::Run(add),
        )
    };
    let needed = || step(add().flag("needed"));
    let one = match missing[..] {
        [] => {
            return Steps::from(retry_after(format!(
                "{} to name a unit as `<unit>` for the process's own checkout or `<checkout>/<unit>` for another checkout, and one of its ports by its own manifest's name, or leave out `port` to name the port the unit listens on",
                change_binds(&others)
            )))
            .or(Recovery::Run(
                Call::new(&["status"]).value("workspace", workspace),
            ))
            .or(Recovery::Run(Call::new(&["show"]).value("names", workspace)));
        }
        [repo] => repo
            .short
            .as_deref()
            .filter(|short| command::line("mxv", &[short]).is_some()),
        _ => None,
    };
    let Some(short) = one else {
        return needed().into();
    };
    let steps = Steps::from(step(add().value("repo", short)));
    if spelled { steps.or(needed()) } else { steps }
}
