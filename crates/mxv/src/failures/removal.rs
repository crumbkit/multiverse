//! The command lines and steps that name a removal or a clean of a
//! workspace, for the hints and recoveries of the removal's failures.

use crumbkit::{Call, Recovery, Then};
use multiverse::Allow;

use crate::cli::RemoveArgs;

/// What each removal of a workspace deletes beside its checkouts, which no
/// refusal stops and which the caller may not know of. The steps of a
/// removal name it, also where they repeat the caller's own command.
pub(crate) const REMOVED_TOO: &str = "the workspace's service data, the secrets that mxv saved for it in the login Keychain, and its workspace manifest, which a person may have written";

/// The sentence of a removal's question that names what of [`REMOVED_TOO`] no
/// other sentence of it does.
const KEYCHAIN_CLAUSE: &str =
    " It deletes the secrets that mxv saved for the workspace in the login Keychain.";

/// Returns the sentence of the question of a removal that names what it
/// deletes and does not list.
pub(crate) fn unlisted_clause() -> String {
    KEYCHAIN_CLAUSE.to_owned()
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
    /// `--dry-run`.
    pub(crate) dry_run: bool,
}

impl RemoveFlags {
    /// Returns the flags of `args`, in a run that is a dry run when
    /// `dry_run`. `--force` covers both uncommitted changes and unmerged or
    /// unpushed commits; `--delete-unmerged` is kept as a hidden compatibility
    /// alias.
    pub(crate) const fn new(args: &RemoveArgs, dry_run: bool) -> Self {
        Self {
            allow: Allow {
                discard_changes: args.force,
                delete_unmerged: args.force || args.delete_unmerged,
            },
            dry_run,
        }
    }

    /// Returns these flags with `--force`.
    pub(super) const fn forced(mut self) -> Self {
        self.allow.discard_changes = true;
        self.allow.delete_unmerged = true;
        self
    }

    /// Reports whether a flag allows the removal to lose work or data that
    /// it otherwise refuses to delete.
    pub(crate) const fn loses(self) -> bool {
        self.allow.discard_changes || self.allow.delete_unmerged
    }

    /// Returns the words after `mxv` of the removal of the workspace `name`
    /// with these flags, such as `["remove", "notes", "--force"]`.
    pub(crate) fn words(self, name: &str) -> Vec<String> {
        let mut words = removal_words(name, self.allow);
        if self.dry_run {
            words.push("--dry-run".to_owned());
        }
        words
    }

    /// Returns what the removal with these flags deletes.
    pub(crate) fn goes(self) -> String {
        let mut goes = Vec::new();
        if self.allow.discard_changes {
            goes.push("each uncommitted change, untracked file and stash of the workspace");
        }
        if self.allow.delete_unmerged {
            goes.push("each commit that only the workspace holds");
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
    } else if allow.delete_unmerged {
        words.push("--delete-unmerged".to_owned());
    }
    words
}
