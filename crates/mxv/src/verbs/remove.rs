//! `mxv remove` of a workspace: its question, and what it refuses.

use crumbkit::{Prose, Run};
use multiverse::{
    CheckoutRemoval, Lifecycle, Removal, RemovalPlan, RemoveAsked, Removed, Workspace,
    WorkspaceKind, WorkspaceName, printable,
};

use super::stopped::stopped_archive;
use super::{configured, parse_name, service_dir, services_clause};
use crate::cli::RemoveArgs;
use crate::clock;
use crate::environment::Environment;
use crate::failures::unfinished::RemoveUnfinished;
use crate::failures::{MxvFailure, RemoveFlags, Unpushed};
use crate::processes;
use crate::question::ending::{a_yes, declared_paths};
use crate::rows::RemovalResult;
use crate::run_failures::RunFailure;

/// Returns why a process outside phase works in `workspace`, which stops
/// its removal unless `flags` have `--force`. A process that phase did not
/// start loses its working directory when the checkouts go.
fn outside_user(
    name: &WorkspaceName,
    workspace: &Workspace,
    flags: RemoveFlags,
) -> Result<Option<String>, crumbkit::Error> {
    let outside = crate::archive::outside_reason(workspace).map_err(MxvFailure::from)?;
    match outside {
        Some(reason) if !flags.allow.discard_changes => Err(MxvFailure::RemoveInUse {
            name: name.to_string(),
            reason,
            flags,
        }
        .into()),
        other => Ok(other),
    }
}

/// Returns the sentence of a removal's question that counts the stash
/// entries of the clones that it deletes, or nothing.
fn stash_clause(removal: &Removal) -> String {
    let stashes: usize = removal
        .checkouts
        .iter()
        .map(|checkout| checkout.stashes().len())
        .sum();
    if stashes == 0 {
        return String::new();
    }
    format!(
        " It deletes {} of the workspace's clones.",
        crate::rows::stashes(u32::try_from(stashes).unwrap_or(u32::MAX))
    )
}

/// Returns the sentences of a removal's question that count the commits that it
/// deletes and that no remote or no branch holds, as its result prints them, or
/// nothing.
fn commits_clause(checkouts: &[CheckoutRemoval]) -> String {
    let lost = checkouts.iter().flat_map(crate::rows::lost_commits);
    lost.map(|commits| format!(" It deletes {commits}."))
        .collect()
}

/// Returns the question of `removal` of the workspace `name`, which names
/// the paths that only the repository's mxv.toml declares disposable when
/// `from_manifest` is set, and the commits and stash entries it deletes.
fn removal_question(name: &WorkspaceName, removal: &Removal, from_manifest: bool) -> String {
    // A person may have edited the workspace manifest by hand, so the
    // question names it.
    let parts = match &removal.workspace_manifest {
        Some(path) => format!(
            "its checkouts, its workspace manifest {} and its record",
            crate::question::seen(path)
        ),
        None => "its checkouts and its record".to_owned(),
    };
    let mut question = if from_manifest {
        format!(
            "Remove the workspace {name}, {parts}? It deletes {}, which only the repository's mxv.toml declares disposable.",
            crate::question::listed(&removal.manifest)
        )
    } else {
        format!("Remove the workspace {name}, {parts}?")
    };
    question.push_str(&commits_clause(&removal.checkouts));
    question.push_str(&stash_clause(removal));
    question
}

/// Returns the last line of the question of `removal` of the workspace
/// `name`, after a line feed. It counts the paths that only a repository's
/// mxv.toml declares disposable, which a yes deletes with `--force` too.
fn last_line(name: &WorkspaceName, removal: &Removal) -> String {
    let paths = declared_paths(removal.manifest.len())
        .map_or_else(String::new, |paths| format!(" and {paths}"));
    let does = format!("deletes the workspace {name}{paths}");
    format!("\n{}", a_yes(&[does], "Remove it?"))
}

/// Returns the sentence of a removal's question that names the process
/// outside phase that `outside` gives in its printable form, or nothing.
pub(super) fn outside_clause(outside: Option<String>) -> String {
    outside.map_or_else(String::new, |reason| format!(" It is in use: {reason}."))
}

/// Removes the workspace that `args` names, after the person confirms, or
/// reports what removing it would do on a dry run. The removal plans again
/// after the confirmation, and refuses when the workspace changed while
/// mxv waited.
pub(crate) fn remove(
    output: &mut Run,
    environment: &Environment,
    args: &RemoveArgs,
    served: &mut crate::proxy::Served,
) -> Result<Prose<RemovalResult>, crumbkit::Error> {
    if args.archived {
        return crate::archive::remove(output, environment, args);
    }
    let name = parse_name(&args.name)?;
    let workspaces = configured(environment)?;
    // Running processes stop the removal unless it is forced, and a forced
    // removal stops them after the person confirms.
    let flags = RemoveFlags::new(args, output.is_dry_run());
    let mut names = Vec::new();
    let mut containers = Vec::new();
    let mut outside = None;
    let mut services = None;
    if let Some(workspace) = workspaces.find(&name).map_err(MxvFailure::from)? {
        services = service_dir(environment, workspace.id.as_ref())?;
        let running = processes::running(environment, &workspace)?;
        if !running.is_empty() && !args.force {
            return Err(RunFailure::Running {
                workspace: name.to_string(),
                processes: running,
            }
            .into());
        }
        // Phase's own units work in the checkouts, so a workspace with
        // running units has no process outside phase to look for.
        if running.is_empty() {
            outside = outside_user(&name, &workspace, flags)?;
        }
        // A volume may hold the only copy of a database, so removing it
        // needs its own flag, and `--force` alone keeps the workspace.
        let found = processes::volumes(environment, &workspace)?;
        if !found.is_empty() && !args.delete_volumes {
            return Err(RunFailure::Volumes {
                workspace: name.to_string(),
                volumes: found.names(),
                flags,
            }
            .into());
        }
        names = found.names();
        containers = processes::containers(environment, &workspace)?;
    }
    let plan = workspaces
        .plan_removal(&name, flags.allow)
        .map_err(MxvFailure::from)?;
    let planned = output.is_dry_run();
    let gone = || -> Result<Prose<RemovalResult>, crumbkit::Error> {
        let path = environment.root()?.path.join(name.as_str());
        Ok(Prose::new(RemovalResult::unchanged(
            &name, &path, false, planned,
        )))
    };
    let removal = match plan {
        RemovalPlan::Ready(removal) => removal,
        RemovalPlan::NotFound => return gone(),
        refused @ (RemovalPlan::Dirty { .. }
        | RemovalPlan::IgnoredFiles { .. }
        | RemovalPlan::StrayCommits { .. }
        | RemovalPlan::Unpushed { .. }
        | RemovalPlan::Stashed { .. }
        | RemovalPlan::Locked { .. }
        | RemovalPlan::Unowned { .. }) => {
            return Err(refusal(environment, &name, flags, refused).into());
        }
    };
    if output.is_dry_run() {
        return Ok(Prose::new(
            RemovalResult::new(&removal, true)
                .with_docker(containers, names)
                .with_services(services.as_deref()),
        ));
    }
    // A repository's own mxv.toml is shared, so the paths that only it
    // makes disposable are deleted only when a person confirms them at the
    // prompt, or when `--force` allows discarding them.
    let from_manifest = !args.force && !removal.manifest.is_empty();
    // `Yes` hides its flag, and only its default holds no `--yes`.
    let passed_yes = args.yes != crumbkit::Yes::default();
    if from_manifest && passed_yes {
        return Err(MxvFailure::ManifestDisposable {
            name: name.to_string(),
            paths: removal.manifest.clone(),
            flags,
        }
        .into());
    }
    let mut question = removal_question(&name, &removal, from_manifest);
    question.push_str(&services_clause(services.as_deref()));
    question.push_str(&crate::failures::removal::unlisted_clause(args.force));
    question.push_str(&outside_clause(outside.as_deref().map(printable)));
    if args.delete_volumes {
        question.push_str(&crate::archive::volumes_clause(&names));
    }
    question.push_str(&last_line(&name, &removal));
    crate::question::confirm(output, args.yes, &question)?;
    let runs = environment.runs()?;
    let archives = crate::archive::archives(environment)?;
    let asked = RemoveAsked::new(args.force, names.clone());
    let outcome = Lifecycle::new(&workspaces, &archives, &runs)
        .with_in_use(crate::archive::outside_reason)
        .with_forget(multiverse::forget_keychain)
        .remove(removal, &asked)
        .map_err(MxvFailure::from)?;
    match outcome {
        Removed::Done(done) => {
            let removed = done.removal;
            let mut held = processes::held_sentences(&name, done.held);
            crate::proxy::sync(
                environment,
                &multiverse::Store::new(environment.records()?),
                &removed.workspace,
                multiverse::SyncMode::IfRunning,
                served,
            );
            held.extend(stopped_archive(environment, &removed.workspace)?);
            Ok(Prose::new(
                RemovalResult::new(&removed, false)
                    .with_docker(containers, names)
                    .with_services(done.services.as_deref())
                    .with_secrets(done.secrets)
                    .with_warnings(held),
            ))
        }
        Removed::Unfinished(left) => Err(RemoveUnfinished::new(*left, &archives).into()),
        // Another removal finished after the question.
        Removed::Unchanged | Removed::Refused(RemovalPlan::NotFound) => gone(),
        Removed::Changed | Removed::Refused(RemovalPlan::Ready(_)) => Err(MxvFailure::Changed {
            name: name.to_string(),
        }
        .into()),
        Removed::Refused(refused) => Err(refusal(environment, &name, flags, refused).into()),
        Removed::Running(processes) => Err(RunFailure::Running {
            workspace: name.to_string(),
            processes,
        }
        .into()),
        Removed::InUse(reason) => Err(MxvFailure::RemoveInUse {
            name: name.to_string(),
            reason,
            flags,
        }
        .into()),
        Removed::Unstoppable(unstoppable) => Err(RunFailure::Unstoppable {
            process: unstoppable.process,
            pid: unstoppable.pid,
            unverified: unstoppable.unverified,
            not_started: Vec::new(),
        }
        .into()),
    }
}

/// Returns the failure of a removal of the workspace `name` that `plan`
/// refuses, where the caller gave `flags`. A plan
/// that is ready refuses nothing, and reads as a workspace that changed.
fn refusal(
    environment: &Environment,
    name: &WorkspaceName,
    flags: RemoveFlags,
    plan: RemovalPlan,
) -> MxvFailure {
    let archives = || crate::archive::unasked_deletes(environment, name);
    let name = name.to_string();
    match plan {
        RemovalPlan::Ready(_) => MxvFailure::Changed { name },
        RemovalPlan::NotFound => MxvFailure::NotFound { name },
        RemovalPlan::Dirty {
            changes,
            uncounted_submodule,
            ..
        } => MxvFailure::Dirty {
            archives: archives(),
            name,
            changes,
            uncounted_submodule,
            flags,
        },
        RemovalPlan::IgnoredFiles {
            paths, warnings, ..
        } => MxvFailure::IgnoredFiles {
            archives: archives(),
            name,
            paths,
            warnings,
            flags,
        },
        RemovalPlan::StrayCommits {
            checkout, commits, ..
        } => MxvFailure::StrayCommits {
            name,
            gone: !checkout.is_dir(),
            path: checkout,
            commits,
            flags,
        },
        RemovalPlan::Unpushed {
            workspace,
            checkout,
            commits,
            held,
            worktrees,
            unread,
            fetched,
        } => MxvFailure::Unpushed {
            archives: archives(),
            name,
            path: checkout,
            work: Box::new(Unpushed {
                in_worktree: workspace.kind == WorkspaceKind::Worktree,
                commits,
                held,
                worktrees,
                unread,
                fetched_ago: fetched.map(|time| crumbkit::Age::since(time, clock::wall_now())),
            }),
            flags,
        },
        RemovalPlan::Stashed {
            checkout, stashes, ..
        } => MxvFailure::Stashed {
            archives: archives(),
            name,
            path: checkout,
            stashes,
            flags,
        },
        RemovalPlan::Locked {
            workspace,
            checkout,
            reason,
        } => MxvFailure::Locked {
            name,
            repository: workspace
                .checkouts
                .iter()
                .find(|listed| listed.path == checkout)
                .map_or_else(|| checkout.clone(), |listed| listed.source.clone()),
            gone: !checkout.is_dir(),
            path: checkout,
            reason,
        },
        RemovalPlan::Unowned { checkout, .. } => MxvFailure::Unowned {
            name,
            path: checkout,
        },
    }
}
