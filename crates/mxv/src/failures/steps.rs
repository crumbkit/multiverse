//! The next steps of each [`MxvFailure`]: its recovery, and then each other
//! step that the caller can take.
//!
//! When a failure has several repairs, the recovery is the one that loses
//! nothing, and one that deletes data comes last. A step is a typed
//! command wherever mxv has one. A hint stands only where the caller alone
//! knows the value, or where no command does the repair.

use std::path::Path;

use crumbkit::{Call, Recovery, Then};
use multiverse::{Allow, printable};

use super::MxvFailure;
use super::add::Resume;
use super::origin::origin_recovery;
use super::recovery::{
    library_steps, locked_recovery, stashed_recovery, stray_recovery, unpushed_recovery,
};
use super::removal::{
    clean_disposable, clean_disposable_dry_run, forced, removal_after, removal_words, remove_words,
    run_removal, unmerged,
};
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
    let (last, rest) = crate::config::SETTINGS
        .split_last()
        .map_or(("", &[][..]), |(last, rest)| (*last, rest));
    format!("{} and {last}", rest.join(", "))
}

/// Returns the next steps of `failure`.
pub(super) fn steps(failure: &MxvFailure) -> Steps {
    match failure {
        MxvFailure::NotFound { .. } => Recovery::Run(Call::new(&["list"])).into(),
        MxvFailure::Replaced { .. } => Recovery::Retry.into(),
        MxvFailure::Creating { name } => {
            Recovery::Run(Call::new(&["remove"]).value("name", name)).into()
        }
        MxvFailure::Exists { name } | MxvFailure::CheckoutNotFound { name, .. } => {
            Recovery::Run(Call::new(&["show"]).value("names", name)).into()
        }
        MxvFailure::BadName { .. } => Recovery::hint(
            "use 1 to 64 letters, digits, '-', '_' and '.', starting with a letter or a digit",
        )
        .into(),
        MxvFailure::Dirty { name, allow, .. } => {
            let repair = "commit, stash or delete the changes";
            or_removal(removal_after(repair, name, *allow), name, forced(*allow))
        }
        MxvFailure::IgnoredFiles { name, allow, .. } => {
            let repair = "move the ignored files you want to keep out of the checkout";
            or_removal(removal_after(repair, name, *allow), name, forced(*allow))
        }
        MxvFailure::ManifestDisposable { name, allow, .. } => {
            Steps::from(clean_disposable_dry_run(name))
                .or(clean_disposable(name))
                .or(Recovery::Terminal(Call::typed(removal_words(name, *allow))))
                .or(run_removal(name, forced(*allow)))
        }
        MxvFailure::Changed { name, allow } => {
            Recovery::Run(Call::typed(remove_words(name, *allow, "--dry-run"))).into()
        }
        MxvFailure::RemoveInUse { name, allow, .. } => {
            let repair = "stop that process or move it out of the workspace";
            // mxv refuses before it looks at the checkouts, so the refusal
            // lists nothing of what the forced removal deletes.
            let check = "check that the workspace holds no uncommitted change, stash or ignored file that you want to keep, because the command deletes them";
            Steps::from(removal_after(repair, name, *allow))
                .or(removal_after(check, name, forced(*allow)))
        }
        MxvFailure::StrayCommits {
            name, path, allow, ..
        } => or_removal(stray_recovery(name, path, *allow), name, unmerged(*allow)),
        MxvFailure::Unpushed {
            name, path, allow, ..
        } => or_removal(unpushed_recovery(name, path, *allow), name, unmerged(*allow)),
        MxvFailure::Stashed {
            name, path, allow, ..
        } => or_removal(stashed_recovery(name, path, *allow), name, forced(*allow)),
        MxvFailure::Locked {
            name,
            repository,
            path,
            allow,
            ..
        } => locked_recovery(name, repository, path, *allow).into(),
        MxvFailure::Unowned { path, .. } => retry_after(format!(
            "move {} out of the way, because git does not list it as a checkout",
            seen(path)
        ))
        .into(),
        MxvFailure::RepairChanged { name } => {
            Recovery::Run(Call::new(&["repair"]).value("name", name)).into()
        }
        MxvFailure::RestoreChanged { name } => Recovery::Run(Call::typed(vec![
            "restore".to_owned(),
            name.clone(),
            "--dry-run".to_owned(),
        ]))
        .into(),
        MxvFailure::DirectoryTaken { path } => another_name()
            .or(retry_after(format!("move {} out of the way", seen(path)))),
        MxvFailure::BranchExists { repository, branch } => another_name().or(retry_after(format!(
            "delete the branch {} in {}",
            printable(branch),
            seen(repository)
        ))),
        MxvFailure::FolderTaken { repository, folder } => Recovery::hint(format!(
            "give the checkout of {} another folder with `--as <FOLDER>` right after its `--repo`, because the folder {} is taken",
            seen(repository),
            printable(folder)
        ))
        .into(),
        MxvFailure::BadFolder { .. } => Recovery::hint(
            "give the checkout a folder with `--as <FOLDER>` right after its `--repo`, of 1 to 64 lowercase letters, digits, '-', '_' and '.', starting with a letter or a digit, other than mxv.toml",
        )
        .into(),
        MxvFailure::Worktrees { .. } => {
            Recovery::Run(Call::new(&["new"]).arg("name").arg("repo")).into()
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
        } => resume_step(name, folder, resume).into(),
        MxvFailure::ExistingFolderInvalid { .. } => {
            Recovery::Run(Call::new(&["new"]).arg("name").arg("repo").arg("as")).into()
        }
        MxvFailure::ResumeBlocked { path, .. } => retry_after(format!(
            "look in {}, keep what you need somewhere else and delete the directory",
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
        MxvFailure::BadConfig { path, line, .. } => retry_after(match line {
            Some(line) => format!(
                "fix line {line} of {}, which may set only {}",
                seen(path),
                settings()
            ),
            None => format!("fix {}, which may set only {}", seen(path), settings()),
        })
        .into(),
        MxvFailure::ConfigUnreadable { path, .. } => {
            Steps::from(retry_after(format!("make {} a readable file", seen(path))))
                .or(retry_after(format!("remove {}", seen(path))))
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
        MxvFailure::PartlyCleaned { path, .. } => Steps::from(retry_after(format!(
            "give the directory {} write permission",
            seen(path.parent().unwrap_or(path))
        )))
        .or(retry_after(format!("delete {} yourself", seen(path)))),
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

/// Returns `first` and then the removal of the workspace `name` with the
/// flags of `allow`, which loses the work that `first` keeps.
fn or_removal(first: Recovery, name: &str, allow: Allow) -> Steps {
    Steps::from(first).or(run_removal(name, allow))
}

/// Returns the step that resumes the unfinished checkout in the folder
/// `folder` of the workspace `name`: the `mxv add` of `resume`, after what
/// that call needs.
pub(crate) fn resume_step(name: &str, folder: &str, resume: &Resume) -> Recovery {
    let mut repairs = Vec::new();
    if let Some(repository) = &resume.gone {
        repairs.push(format!(
            "put the repository {} back, because mxv resumes the checkout only from there",
            seen(repository)
        ));
    }
    if let Some((manifest, other)) = &resume.manifest {
        repairs.push(next_manifest(manifest, other));
    }
    let call = resume.call(name, folder);
    if repairs.is_empty() {
        Recovery::Run(call)
    } else {
        Recovery::after(repairs.join("; "), Then::Run(call))
    }
}

/// Returns how to write the workspace manifest that replaces `manifest`
/// once the workspace, whose one checkout is in `folder`, has two. mxv
/// refuses a file in a repository or under the workspaces' root, so the
/// text says where the file goes.
fn next_manifest(manifest: &Path, folder: &str) -> String {
    format!(
        "write the workspace manifest that the workspace reads once it has two checkouts, in a file outside every git repository and outside the workspaces' root, with each path relative to the workspace's directory, such as `cwd = \"{folder}\"` for a process that ran at the root of {folder}; mxv replaces {} with a copy of it and leaves your file as it is",
        seen(manifest),
        folder = printable(folder)
    )
}
