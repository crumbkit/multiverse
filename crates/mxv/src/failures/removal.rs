//! The command lines and steps that name a removal or a clean of a
//! workspace, for the hints and recoveries of the removal's failures.

use crumbkit::{Call, Recovery, Then};
use multiverse::Allow;

use super::steps::{Steps, retry_after};
use crate::cli::RemoveArgs;

/// What each removal of a workspace deletes beside its checkouts, which no
/// refusal stops and which the caller may not know of. The steps of a
/// removal name it, also where they repeat the caller's own command.
pub(crate) const REMOVED_TOO: &str = "the workspace's service data, the secrets that mxv saved for it in the login Keychain, and its workspace manifest, which a person may have written";

/// The work that `git status` does not show in a checkout. It stops a removal
/// without `--force`. A removal with `--force` deletes it and does not look for
/// it, so the question, the dry run and each step of such a removal name it.
pub(crate) const HIDDEN_WORK: &str = "each edit of a file that git's index marks skip-worktree or assume-unchanged, each change, stash entry and ignored file inside a submodule, each file that git does not list, and each paused operation";

/// The sentence of a removal's question that names what of [`REMOVED_TOO`] no
/// other sentence of it does.
const KEYCHAIN_CLAUSE: &str =
    " It deletes the secrets that mxv saved for the workspace in the login Keychain.";

/// Returns the sentences of the question of a removal that name what it
/// deletes and does not list, with [`HIDDEN_WORK`] when `forced`.
pub(crate) fn unlisted_clause(forced: bool) -> String {
    if forced {
        format!("{KEYCHAIN_CLAUSE} {}", forced_clause())
    } else {
        KEYCHAIN_CLAUSE.to_owned()
    }
}

/// Returns the sentence of the question and of the dry run of a removal with
/// `--force` that names [`HIDDEN_WORK`].
pub(crate) fn forced_clause() -> String {
    format!(
        "With --force, mxv does not look for work that git status does not show, and the removal deletes it too: {HIDDEN_WORK}."
    )
}

/// The sentence of the question of an archive's removal, and of its dry run,
/// that names the secrets that go with it.
pub(crate) const SECRETS_CLAUSE: &str = " It deletes the secrets that mxv saved for the archive's workspace in the login Keychain, when no live workspace uses them.";

/// What the caller gave to `mxv remove` of a workspace. `--yes` is no part
/// of it, because no step repeats it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct RemoveFlags {
    /// `--force` and `--delete-unmerged`.
    pub(crate) allow: Allow,
    /// `--delete-volumes`.
    pub(crate) delete_volumes: bool,
    /// `--dry-run`.
    pub(crate) dry_run: bool,
}

impl RemoveFlags {
    /// Returns the flags of `args`, in a run that is a dry run when
    /// `dry_run`.
    pub(crate) const fn new(args: &RemoveArgs, dry_run: bool) -> Self {
        Self {
            allow: Allow {
                discard_changes: args.force,
                delete_unmerged: args.delete_unmerged,
            },
            delete_volumes: args.delete_volumes,
            dry_run,
        }
    }

    /// Returns these flags with `--force`.
    pub(super) const fn forced(mut self) -> Self {
        self.allow.discard_changes = true;
        self
    }

    /// Returns these flags with `--delete-unmerged`.
    pub(super) const fn unmerged(mut self) -> Self {
        self.allow.delete_unmerged = true;
        self
    }

    /// Returns these flags with `--delete-volumes`.
    pub(crate) const fn with_volumes(mut self) -> Self {
        self.delete_volumes = true;
        self
    }

    /// Reports whether a flag allows the removal to lose work or data that
    /// it otherwise refuses to delete.
    pub(crate) const fn loses(self) -> bool {
        self.allow.discard_changes || self.allow.delete_unmerged || self.delete_volumes
    }

    /// Returns the words after `mxv` of the removal of the workspace `name`
    /// with these flags, such as `["remove", "notes", "--force"]`.
    pub(crate) fn words(self, name: &str) -> Vec<String> {
        let mut words = removal_words(name, self.allow);
        if self.delete_volumes {
            words.push("--delete-volumes".to_owned());
        }
        if self.dry_run {
            words.push("--dry-run".to_owned());
        }
        words
    }

    /// Returns what the removal with these flags deletes.
    pub(crate) fn goes(self) -> String {
        let mut goes = Vec::new();
        if self.allow.discard_changes {
            goes.push("each uncommitted change, stash and ignored file of the workspace");
            goes.push(HIDDEN_WORK);
        }
        if self.allow.delete_unmerged {
            goes.push("each commit that only the workspace holds");
        }
        if self.delete_volumes {
            goes.push("its docker volumes with the data in them");
        }
        format!(
            "{}the workspace with its checkouts, {REMOVED_TOO}",
            goes.iter()
                .map(|part| format!("{part}, and "))
                .collect::<String>()
        )
    }

    /// Returns the step that removes the workspace `name` with these flags,
    /// after `check`. A person takes it in a terminal, because it can lose
    /// work. After a dry run it is a dry run too, which loses nothing.
    pub(crate) fn person(self, name: &str, check: &str) -> Recovery {
        let call = Call::typed(self.words(name));
        Recovery::after(
            format!("{check}, because the command deletes {}", self.goes()),
            if self.dry_run {
                Then::Run(call)
            } else {
                Then::Terminal(call)
            },
        )
    }
}

/// Returns the words after `mxv` of a removal of the workspace `name` with
/// the flags that `allow` stands for, such as `["remove", "notes",
/// "--force"]`.
fn removal_words(name: &str, allow: Allow) -> Vec<String> {
    let mut words = vec!["remove".to_owned(), name.to_owned()];
    if allow.discard_changes {
        words.push("--force".to_owned());
    }
    if allow.delete_unmerged {
        words.push("--delete-unmerged".to_owned());
    }
    words
}

/// Returns the words after `mxv` of `mxv clean NAME --disposable --idle
/// 0s` for the workspace `name`, which deletes the workspace's whole
/// disposable set, the paths that only a repository's own `mxv.toml`
/// declares included, and no file outside that set.
fn clean_words(name: &str) -> Vec<String> {
    ["clean", name, "--disposable", "--idle", "0s"]
        .map(str::to_owned)
        .to_vec()
}

/// Returns the steps of a removal with `--yes` of the workspace `name` that
/// only paths that a repository's own `mxv.toml` declares disposable stop. The
/// error lists them, and no step repeats what a repository chose. The first works whatever uses the workspace. `mxv clean` skips a
/// workspace in which a process works, the caller's shell included, so its
/// step says so.
pub(super) fn manifest_disposable(name: &str, flags: RemoveFlags) -> Steps {
    Steps::from(retry_after(
        "move the paths that this error lists out of the workspace, to a directory that you keep",
    ))
    .or(Recovery::after(
        "check that you need nothing in the paths that this error lists, and leave the workspace's directory, because the command deletes these paths and every other disposable directory of the workspace, such as target/ and node_modules/, and skips a workspace in use; the removal still follows it",
        Then::Terminal(Call::typed(clean_words(name))),
    ))
    .or(flags.person(
        name,
        "check that you need nothing in the paths that this error lists, which go too",
    ))
}

/// Returns the steps of a removal of the workspace `name` that its docker
/// volumes stop: the dry run that names what goes, and then the removal for a
/// person who has copied the data out.
pub(crate) fn volumes_kept(name: &str, flags: RemoveFlags) -> Steps {
    let flags = flags.with_volumes();
    let look = RemoveFlags {
        dry_run: true,
        ..flags
    };
    let steps = Steps::from(Recovery::Run(Call::typed(look.words(name))));
    if flags.dry_run {
        return steps;
    }
    steps.or(flags.person(
        name,
        "copy any data that you need out of the volumes that this error lists",
    ))
}
