//! The next steps of refused binds, which name the commands that repair
//! them.

use std::path::{Path, PathBuf};

use crumbkit::{Call, Recovery, Then};
use multiverse::MissingRepo;

use crate::command;
use crate::failures::add::OWN_ADDRESS;
use crate::failures::steps::{Steps, retry_after};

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
    /// mirror records no address, so the step would drop the user unsaid.
    pub(super) short: Option<String>,
    /// The path of its mirror below the mirror directory, which is the same
    /// for each spelling of the repository.
    pub(super) key: PathBuf,
    /// Whether the workspace manifest declares the need. `mxv add --needed`
    /// reads only the needs of each checkout's own file.
    pub(super) in_workspace_manifest: bool,
}

impl Missing {
    /// Returns the repository `repo` of a need.
    pub(super) fn of(repo: &MissingRepo) -> Self {
        let origin = &repo.origin;
        Self {
            given: origin.to_string(),
            short: origin.short_form().filter(|_| !origin.names_another_user()),
            key: origin.mirror_in(Path::new("")),
            in_workspace_manifest: repo.in_workspace_manifest,
        }
    }
}

/// Returns the steps of refused binds of `workspace`. With no origin they
/// change the binds. Otherwise they add the repositories, after a repair of
/// the binds that name no missing one.
///
/// `mxv add --repo` adds one repository by the short form that a command line
/// prints. When its need gives a URL, a second step serves a host that only
/// that URL reaches: `mxv add --needed`, or for a need of the workspace
/// manifest an `mxv add --repo` whose address the caller gives.
///
/// `mxv add --needed` alone adds several repositories, or one that a need gives
/// without a short form: the repository of every need that a variable
/// requires, which each refused need of a checkout's own file is. It reads no
/// need of the workspace manifest, so each of several repositories that only
/// that file names gets an `mxv add --repo` with its short form. When one of
/// them has none, or its need gives a URL, the last step is the
/// `mxv add --repo` whose address the caller gives.
pub(super) fn binds_steps(workspace: &str, binds: &[BindRepo<'_>]) -> Steps {
    let mut missing: Vec<&Missing> = binds.iter().filter_map(|(_, repo)| repo.as_ref()).collect();
    // The first of one repository stays: a need that `mxv add --needed` reads,
    // and then one without a short form.
    missing.sort_unstable_by_key(|repo| {
        let short = repo.short.is_some();
        (&repo.key, repo.in_workspace_manifest, short, &repo.given)
    });
    let all = missing.clone();
    let spelled = |repo: &Missing| {
        all.iter().any(|other| {
            other.key == repo.key && other.short.as_deref() != Some(other.given.as_str())
        })
    };
    missing.dedup_by_key(|repo| &repo.key);
    let others: Vec<&str> = binds
        .iter()
        .filter(|(_, repo)| repo.is_none())
        .map(|(variable, _)| *variable)
        .collect();
    let add = || Call::new(&["add"]).value("workspace", workspace);
    let step = |address: Option<&str>, add: Call| {
        let change =
            (!others.is_empty()).then(|| format!("{}, as each cause names", change_binds(&others)));
        let repairs: Vec<&str> = change.as_deref().into_iter().chain(address).collect();
        if repairs.is_empty() {
            return Recovery::Run(add);
        }
        Recovery::after(repairs.join(", and "), Then::Run(add))
    };
    let needed = || step(None, add().flag("needed"));
    let by_repo = |repo: &Missing| {
        let short = repo.short.as_deref();
        short
            .filter(|short| command::line("mxv", &[short]).is_some())
            .map(|short| step(None, add().value("repo", short)))
    };
    let by_address = || step(Some(OWN_ADDRESS), add().arg("repo"));
    match missing[..] {
        [] => Steps::from(retry_after(format!(
            "{} to name a unit as `<unit>` for the process's own checkout or `<checkout>/<unit>` for another checkout, and one of its ports by its own manifest's name, or leave out `port` to name the port the unit listens on",
            change_binds(&others)
        )))
        .or(Recovery::Run(
            Call::new(&["status"]).value("workspace", workspace),
        ))
        .or(Recovery::Run(Call::new(&["show"]).value("names", workspace))),
        [repo] => match by_repo(repo) {
            Some(first) if !spelled(repo) => first.into(),
            first => {
                let whole = if repo.in_workspace_manifest {
                    by_address()
                } else {
                    needed()
                };
                match first {
                    Some(first) => Steps::from(first).or(whole),
                    None => whole.into(),
                }
            }
        },
        _ => {
            let (own, read): (Vec<&Missing>, Vec<&Missing>) = missing
                .iter()
                .copied()
                .partition(|repo| repo.in_workspace_manifest);
            let mut steps: Vec<Recovery> = Vec::new();
            if !read.is_empty() {
                steps.push(needed());
            }
            steps.extend(own.iter().filter_map(|repo| by_repo(repo)));
            if own.iter().any(|repo| spelled(repo) || by_repo(repo).is_none()) {
                steps.push(by_address());
            }
            let mut steps = steps.into_iter();
            let first = steps.next().unwrap_or_else(needed);
            steps.fold(first.into(), Steps::or)
        }
    }
}
