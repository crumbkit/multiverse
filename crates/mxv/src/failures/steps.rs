//! The next steps of each [`MxvFailure`]: its recovery, and then each other
//! step that the caller can take.
//!
//! When a failure has several repairs, the recovery is the one that loses
//! nothing, and one that deletes data comes last. A step is a typed
//! command wherever mxv has one. A hint stands only where the caller alone
//! knows the value, or where no command does the repair.

use std::path::Path;

use crumbkit::{Call, Recovery, Then};
use multiverse::in_quotes;

use super::MxvFailure;
use super::add::Resume;
use super::origin::origin_recovery;
use super::recovery::{library_steps, locked, move_away, stashed, stray};
use super::removal::{RemoveFlags, manifest_disposable};
use super::unpushed;
use crate::command::git_in;
use crate::formats;
use crate::question::seen;

/// What the caller of a failed command can do next.
#[derive(Debug)]
pub(crate) struct Steps {
    /// The step to take first.
    pub(crate) recovery: Recovery,
    /// The other steps, in the order to try them.
    pub(crate) alternatives: Vec<Recovery>,
}

impl From<Recovery> for Steps {
    fn from(recovery: Recovery) -> Self {
        Self {
            recovery,
            alternatives: Vec::new(),
        }
    }
}

impl Steps {
    /// Returns the steps with `step` after them.
    pub(crate) fn or(mut self, step: Recovery) -> Self {
        self.alternatives.push(step);
        self
    }
}

/// Returns the step that makes `repair` and then runs the same command
/// again, with every word and flag that the caller gave. `repair` names no
/// mxv command, because a command belongs in a typed call.
pub(crate) fn retry_after(repair: impl Into<String>) -> Recovery {
    Recovery::after(repair, Then::Retry)
}

/// Returns the keys that the config file may set, as a repair names them.
fn settings() -> String {
    let mut names = crate::config::settings();
    let last = names.pop().unwrap_or_default();
    format!("{} and {last}", names.join(", "))
}

/// Returns the steps of a config file at `path` that mxv refuses at `line`.
/// For a key that is no setting, the last step prints the file's schema.
fn bad_config(path: &Path, line: Option<usize>, unknown_key: bool) -> Steps {
    let fix = Steps::from(retry_after(match line {
        Some(line) => format!(
            "fix line {line} of {}, which may set only {}",
            seen(path),
            settings()
        ),
        None => format!("fix {}, which may set only {}", seen(path), settings()),
    }));
    if unknown_key {
        fix.or(Recovery::Run(formats::show_config()))
    } else {
        fix
    }
}

/// Returns the next steps of `failure`.
pub(super) fn steps(failure: &MxvFailure) -> Steps {
    match failure {
        MxvFailure::NotFound { .. } => Recovery::Run(Call::new(&["list"])).into(),
        MxvFailure::Replaced { .. } => Recovery::Retry.into(),
        MxvFailure::Creating { name } => {
            Recovery::Run(Call::new(&["remove"]).value("name", name)).into()
        }
        MxvFailure::Exists { name } => {
            Recovery::Run(Call::new(&["show"]).value("names", name)).into()
        }
        MxvFailure::CheckoutNotFound { name, .. } => {
            Recovery::Run(Call::new(&["status"]).value("workspace", name)).into()
        }
        MxvFailure::BadName { .. } => Recovery::hint(
            "use 1 to 64 letters, digits, '-', '_' and '.', starting with a letter or a digit",
        )
        .into(),
        MxvFailure::Dirty { .. }
        | MxvFailure::IgnoredFiles { .. }
        | MxvFailure::Unpushed { .. }
        | MxvFailure::Stashed { .. } => work_steps(failure),
        MxvFailure::ManifestDisposable { name, flags, .. } => manifest_disposable(name, *flags),
        MxvFailure::Changed { .. } => retry_after("look at the workspace as it now stands").into(),
        MxvFailure::RemoveInUse { name, flags, .. } => or_removal(
            "stop that process or move it out of the workspace",
            name,
            flags.forced(),
        ),
        MxvFailure::StrayCommits {
            name,
            path,
            gone,
            flags,
            ..
        } => or_removal(&stray(path, *gone), name, flags.unmerged()),
        MxvFailure::Locked {
            repository,
            path,
            gone,
            ..
        } => retry_after(locked(repository, path, *gone)).into(),
        MxvFailure::Unowned { path, .. } => retry_after(format!(
            "move {} out of the way, because git does not list it as a checkout",
            seen(path)
        ))
        .into(),
        MxvFailure::RepairChanged { name } => repair_changed(name),
        MxvFailure::RestoreChanged { name, given } => {
            crate::archive::failure::restore_changed(name, *given)
        }
        MxvFailure::DirectoryTaken { path } => another_name()
            .or(retry_after(format!("move {} out of the way", seen(path)))),
        MxvFailure::BranchExists { repository, branch } => another_name().or(retry_after(format!(
            "give the branch {} another name with {}, which keeps its commits",
            in_quotes(branch),
            git_in(
                repository,
                &[&"branch", &"-m", &branch.as_str()],
                "<BRANCH>",
                "branch -m"
            )
        ))),
        MxvFailure::FolderTaken { repository, folder } => Recovery::hint(format!(
            "give the checkout of {} another folder with `--as <FOLDER>` right after its `--repo`, because the folder {} is taken",
            seen(repository),
            in_quotes(folder)
        ))
        .into(),
        MxvFailure::BadFolder { .. } => Recovery::hint(
            "give the checkout a folder with `--as <FOLDER>` right after its `--repo`, of 1 to 64 lowercase letters, digits, '-', '_' and '.', starting with a letter or a digit, other than mxv.toml",
        )
        .into(),
        MxvFailure::Worktrees { .. } => {
            Recovery::Run(Call::new(&["new"]).arg("name").arg("repo").flag("no_sweep")).into()
        }
        MxvFailure::ManifestNeeded {
            manifest,
            folder,
            given,
            ..
        } => Recovery::after(next_manifest(manifest, folder), Then::Run(given.with_manifest()))
            .into(),
        MxvFailure::Incomplete {
            name,
            folder,
            resume,
            ..
        } => resume_steps(name, folder, resume),
        MxvFailure::ExistingFolderInvalid { .. } => {
            let new = Call::new(&["new"]).arg("name").arg("repo").arg("as");
            Recovery::Run(new.flag("no_sweep")).into()
        }
        MxvFailure::ResumeBlocked { path, .. } => retry_after(format!(
            "move {} out of the workspace, to a directory that you keep",
            seen(path)
        ))
        .into(),
        MxvFailure::OriginRefused { refusal } => {
            Recovery::hint(origin_recovery(*refusal)).into()
        }
        MxvFailure::NoHome => retry_after("set HOME to your home directory").into(),
        MxvFailure::RelativeRoot { .. } => {
            Steps::from(retry_after("set MXV_ROOT to an absolute path")).or(retry_after(
                "unset MXV_ROOT to use the config file or the default root",
            ))
        }
        MxvFailure::BadConfig {
            path,
            line,
            unknown_key,
            ..
        } => bad_config(path, *line, *unknown_key),
        MxvFailure::ConfigUnreadable { path, .. } => {
            Steps::from(retry_after(format!("make {} a readable file", seen(path))))
                .or(retry_after(format!(
                    "{}, so that mxv uses its defaults",
                    move_away(path)
                )))
        }
        MxvFailure::NoLimit {
            path,
            idle,
            disposable,
        } => Steps::from(retry_after(format!(
            "set `max_disposable = \"50GiB\"` in {}",
            seen(path)
        )))
        .or(Recovery::Run(clean_all_dry_run(*idle, *disposable))),
        // Deleting an entry needs write permission on the directory that
        // holds it, so the repair names that directory.
        MxvFailure::PartlyCleaned { .. } => Steps::from(retry_after(
            "give the directory that holds the path that this error names write permission",
        ))
        .or(retry_after(
            "move the path that this error names to another directory",
        )),
        MxvFailure::Library(error) => library_steps(error),
    }
}

/// Returns the first step of a refusal of a new workspace whose name is
/// taken. No command takes it, because the caller alone knows the name.
fn another_name() -> Steps {
    Recovery::hint("choose another name for the workspace").into()
}

/// Returns the dry run of `mxv clean --all` with the `--idle` and
/// `--disposable` that the caller gave, which shows what the clean would
/// free and deletes nothing.
fn clean_all_dry_run(idle: Option<std::time::Duration>, disposable: bool) -> Call {
    let mut words = vec!["clean".to_owned(), "--all".to_owned()];
    if let Some(idle) = idle {
        words.extend(["--idle".to_owned(), format!("{}s", idle.as_secs())]);
    }
    if disposable {
        words.push("--disposable".to_owned());
    }
    words.push("--dry-run".to_owned());
    Call::typed(words)
}

/// Returns the steps of a refused removal of the workspace `name`: the same
/// command after `repair`, which loses nothing, and then the removal with
/// `flags`, which a person takes, because it loses what stopped the first.
fn or_removal(repair: &str, name: &str, flags: RemoveFlags) -> Steps {
    Steps::from(retry_after(repair)).or(or_person(name, flags))
}

/// Returns the last step of [`or_removal`].
fn or_person(name: &str, flags: RemoveFlags) -> Recovery {
    flags.person(
        name,
        "check that you need nothing that this error names and nothing else that goes",
    )
}

/// Returns the steps of `failure`, a removal that work stops: uncommitted
/// changes, ignored files, unpushed commits or stash entries.
fn work_steps(failure: &MxvFailure) -> Steps {
    if let MxvFailure::Dirty {
        name,
        uncounted_submodule,
        flags,
        archives,
        ..
    } = failure
    {
        if *uncounted_submodule {
            let first = "move each submodule that this error says mxv cannot read out of the workspace first, and run no git command in the checkout before that, because git then runs in the submodule's folder too, with the config and the hooks of the repository there";
            return or_archive(archives.is_some(), &[first], name, flags.forced());
        }
        let commit = "commit each change, or move it out of the workspace, and discard nothing without asking a person; do the same inside a submodule, whose changes `git status --ignore-submodules=none` shows, apply a stash entry of a submodule there first, clear a file's skip-worktree or assume-unchanged mark so that git can commit it, and finish a paused operation; move a checkout that has no .git or that git cannot read out of the workspace whole";
        return or_archive(archives.is_some(), &[commit], name, flags.forced());
    }
    if let MxvFailure::IgnoredFiles {
        name,
        flags,
        archives,
        ..
    } = failure
    {
        let away = "move each ignored file that this error lists out of the workspace, to a directory that you keep";
        return or_archive(archives.is_some(), &[away], name, flags.forced());
    }
    if let MxvFailure::Unpushed {
        name,
        path,
        work,
        flags,
        archives,
    } = failure
    {
        let repairs = unpushed::repairs(path, work);
        let repairs: Vec<&str> = repairs.iter().map(String::as_str).collect();
        return or_archive(archives.is_some(), &repairs, name, flags.unmerged());
    }
    let MxvFailure::Stashed {
        name,
        path,
        flags,
        archives,
        ..
    } = failure
    else {
        return Recovery::Retry.into();
    };
    or_archive(archives.is_some(), &[&stashed(path)], name, flags.forced())
}

/// Returns the steps of [`or_removal`], with one for each of `repairs`, after
/// the archive of the workspace when `archives`, because the archive keeps what
/// stopped the removal and changes nothing by hand. After a dry run it is a dry
/// run too.
fn or_archive(archives: bool, repairs: &[&str], name: &str, flags: RemoveFlags) -> Steps {
    let archive = archives.then(|| {
        let archive = crate::calls::archive(name);
        Recovery::Run(if flags.dry_run {
            crate::calls::dry_run(archive)
        } else {
            archive
        })
    });
    let repairs = repairs.iter().map(|repair| retry_after(*repair));
    let mut steps = archive.into_iter().chain(repairs);
    let Some(first) = steps.next() else {
        return or_person(name, flags).into();
    };
    let steps = steps.fold(Steps::from(first), Steps::or);
    steps.or(or_person(name, flags))
}

/// Returns the steps of a repair of the records of `name` that changed after
/// the question: its dry run, and then the repair for a person, who has not
/// seen what it does now.
fn repair_changed(name: &str) -> Steps {
    let repair = |last: &[&str]| {
        let words = ["repair", name].into_iter().chain(last.iter().copied());
        Call::typed(words.map(str::to_owned).collect())
    };
    Steps::from(Recovery::Run(repair(&["--dry-run"]))).or(Recovery::after(
        format!(
            "then check that you can do without what goes, because the command can delete {}",
            crate::caller::REPAIR_GOES
        ),
        Then::Terminal(repair(&[])),
    ))
}

/// Returns the steps that resume the unfinished checkout in the folder
/// `folder` of the workspace `name`: the `mxv add` of `resume`, after what
/// that call needs. A record whose branch has the workspace's name does not
/// say whether the stopped `mxv add` named that branch of the origin, so the
/// other step names it.
pub(crate) fn resume_steps(name: &str, folder: &str, resume: &Resume) -> Steps {
    let step = |branch: Option<&str>, first: Option<String>| {
        let mut repairs: Vec<String> = first.into_iter().collect();
        if let Some(repository) = &resume.gone {
            repairs.push(format!(
                "put the repository {} back, because mxv resumes the checkout only from there",
                seen(repository)
            ));
        }
        if let Some((manifest, other)) = &resume.manifest {
            repairs.push(next_manifest(manifest, other));
        }
        let call = resume.call(name, folder, branch);
        if repairs.is_empty() {
            Recovery::Run(call)
        } else {
            Recovery::after(repairs.join("; "), Then::Run(call))
        }
    };
    let steps = Steps::from(step(resume.branch.as_deref(), None));
    if resume.branch.is_some() {
        return steps;
    }
    steps.or(step(
        Some(name),
        Some(format!(
            "check that the first run had `--branch {name}`, or a `--pr` of that branch"
        )),
    ))
}

/// Returns how to write the workspace manifest that replaces `manifest`
/// once the workspace, whose one checkout is in `folder`, has two. mxv
/// refuses a file in a repository or under the workspaces' root, so the
/// text says where the file goes.
fn next_manifest(manifest: &Path, folder: &str) -> String {
    format!(
        "write the workspace manifest that the workspace reads once it has two checkouts, in a file outside every git repository and outside the workspaces' root, with each path relative to the workspace's directory, such as `cwd = \"<FOLDER>\"` for a process that ran at the root of the checkout in the folder {folder}; mxv replaces {} with a copy of it and leaves your file as it is",
        seen(manifest),
        folder = in_quotes(folder)
    )
}
