use crumbkit::{Call, Failure as _, Recovery, Then};
use multiverse::{Allow, SshRefusal};

use super::{
    MxvFailure, RESTORE_CHANGED, RESTORE_STOPPED_HOLDS_OTHER_FILES, SSH_AUTHENTICATION_FAILED,
    SSH_HOST_KEY_CHANGED, SSH_HOST_KEY_UNVERIFIED, WORKSPACE_NOT_FOUND,
};

#[test]
fn a_record_that_is_gone_at_a_write_reads_as_a_workspace_that_is_not_found() {
    let failure = MxvFailure::from(multiverse::Error::RecordMissing {
        name: "triage".parse().unwrap(),
    });

    assert_eq!(failure.code(), WORKSPACE_NOT_FOUND);
    assert_eq!(failure.to_string(), "no workspace is named triage");
    let Recovery::Run(call) = failure.recovery() else {
        panic!("{failure:?} offers no call");
    };
    let expected = Call::new(&["list"]);
    assert_eq!(format!("{call:?}"), format!("{expected:?}"));
}

#[test]
fn a_workspace_replaced_during_a_lock_wait_is_not_found_and_names_the_new_stable_id() {
    let failure = MxvFailure::Replaced {
        name: "triage".to_owned(),
        id: "0123456789abcdef0123456789abcdef".to_owned(),
    };

    assert_eq!(failure.code(), WORKSPACE_NOT_FOUND);
    assert_eq!(
        failure.to_string(),
        "the workspace triage was archived or removed while mxv waited for its lock, and another workspace, with the stable id 0123456789abcdef0123456789abcdef, took the name, so mxv changed nothing; run the command again to act on the new workspace"
    );
    let Recovery::Hint(hint) = failure.recovery() else {
        panic!("{failure:?} offers no hint");
    };
    assert!(hint.contains("run the command again"), "{hint}");
}

#[test]
fn a_restore_whose_records_changed_after_the_question_offers_its_dry_run() {
    let failure = MxvFailure::RestoreChanged {
        name: "triage".to_owned(),
    };

    assert_eq!(failure.code(), RESTORE_CHANGED);
    assert_eq!(
        failure.to_string(),
        "the records of triage changed after mxv asked, so mxv changed nothing"
    );
    let Recovery::Run(call) = failure.recovery() else {
        panic!("{failure:?} offers no call");
    };
    let expected = Call::typed(vec![
        "restore".to_owned(),
        "triage".to_owned(),
        "--dry-run".to_owned(),
    ]);
    assert_eq!(format!("{call:?}"), format!("{expected:?}"));
}

#[test]
fn a_stopped_restore_beside_the_persons_files_names_them_and_says_to_move_them() {
    let failure = MxvFailure::from(multiverse::Error::StoppedRestoreHoldsOtherFiles {
        name: "triage".parse().unwrap(),
        path: "/work/triage".into(),
        found: multiverse::OtherFiles::Entries(vec!["mine.txt".to_owned(), "notes".to_owned()]),
    });

    assert_eq!(failure.code(), RESTORE_STOPPED_HOLDS_OTHER_FILES);
    assert_eq!(
        failure.to_string(),
        "a stopped restore of triage made the directory /work/triage, which now holds entries that the restore did not make, so mxv deleted nothing and kept the record of what the restore made: mine.txt, notes"
    );
    assert_eq!(
        hint(&failure),
        "move or delete these entries of /work/triage, which the stopped restore did not make, and run the command again: mine.txt, notes"
    );
    let fields: Vec<String> = failure
        .fields()
        .iter()
        .map(|field| field.name().to_owned())
        .collect();
    assert_eq!(fields, ["name", "path", "paths"]);
}

/// Returns the failure of an ssh refusal of `refusal` by the host
/// `git.example.com` on port `port`.
fn ssh_refused(refusal: SshRefusal, port: Option<u16>) -> MxvFailure {
    MxvFailure::from(multiverse::Error::SshRefused {
        remote: Box::new(
            multiverse::RepoUrl::parse("ssh://git@git.example.com/acme/app.git").unwrap(),
        ),
        login: "git@git.example.com".to_owned(),
        port,
        refusal,
        message: "Host key verification failed.".to_owned(),
    })
}

/// Returns the advice of `failure`'s recovery.
fn hint(failure: &MxvFailure) -> String {
    let Recovery::Hint(text) = failure.recovery() else {
        panic!("{failure:?} offers no advice");
    };
    text
}

#[test]
fn each_ssh_refusal_has_its_own_code_and_names_the_remote_and_the_host() {
    for (refusal, code) in [
        (SshRefusal::AuthenticationFailed, SSH_AUTHENTICATION_FAILED),
        (SshRefusal::HostKeyUnverified, SSH_HOST_KEY_UNVERIFIED),
        (SshRefusal::HostKeyChanged, SSH_HOST_KEY_CHANGED),
    ] {
        let failure = ssh_refused(refusal, None);
        assert_eq!(failure.code(), code);
        let fields: Vec<String> = failure
            .fields()
            .iter()
            .map(|field| format!("{field:?}"))
            .collect();
        let fields = fields.join("\n");
        for value in [
            "ssh://git@git.example.com/acme/app.git",
            "git.example.com",
            "Host key verification failed.",
        ] {
            assert!(fields.contains(value), "{value} is missing from {fields}");
        }
        assert!(hint(&failure).contains("git.example.com"), "{failure:?}");
    }
    let unverified = hint(&ssh_refused(SshRefusal::HostKeyUnverified, Some(2222)));
    assert!(
        unverified.contains("`ssh -p 2222 git@git.example.com`"),
        "{unverified}"
    );
    let changed = hint(&ssh_refused(SshRefusal::HostKeyChanged, Some(2222)));
    assert!(
        changed.contains("`ssh-keygen -R '[git.example.com]:2222'`"),
        "{changed}"
    );
}

#[test]
fn a_command_in_an_ssh_recovery_holds_a_login_only_when_a_shell_reads_it_as_written() {
    for (login, words) in [
        (
            "first.last@corp.invalid@example.invalid",
            "ssh first.last@corp.invalid@example.invalid`",
        ),
        ("git@[::1]", "ssh git@::1`"),
        ("a;id@example.invalid", "ssh example.invalid`"),
        ("$(id)@example.invalid", "ssh example.invalid`"),
    ] {
        let failure = MxvFailure::from(multiverse::Error::SshRefused {
            remote: Box::new(multiverse::RepoUrl::parse("ssh://git@example.invalid/a").unwrap()),
            login: login.to_owned(),
            port: None,
            refusal: SshRefusal::HostKeyUnverified,
            message: String::new(),
        });
        assert!(
            hint(&failure).contains(words),
            "{login}: {}",
            hint(&failure)
        );
    }
}

#[test]
fn a_command_in_a_fetch_recovery_holds_an_origin_only_when_a_shell_reads_it_as_written() {
    for (origin, word) in [
        (
            "https://example.invalid/acme/app",
            "https://example.invalid/acme/app",
        ),
        ("ssh://a;id@example.invalid/acme/app", "<ORIGIN>"),
        ("https://example.invalid/acme/$(id)", "<ORIGIN>"),
        ("git@git.sr.ht:~someone/app", "'git@git.sr.ht:~someone/app'"),
    ] {
        let origin = Box::new(multiverse::RepoUrl::parse(origin).unwrap());
        let fetch = MxvFailure::from(multiverse::Error::MirrorFetchFailed {
            origin: origin.clone(),
            mirror: "/srv/mirror.git".into(),
            message: String::new(),
            record_removed: false,
        });
        assert!(
            hint(&fetch).contains(&format!("`git ls-remote {word}`")),
            "{}",
            hint(&fetch)
        );
        assert_eq!(
            hint(&fetch).contains("replacing <ORIGIN> with the origin that the error names"),
            word == "<ORIGIN>",
            "{}",
            hint(&fetch)
        );
        let branch = MxvFailure::from(multiverse::Error::OriginNoBranch {
            origin,
            mirror: "/srv/mirror.git".into(),
        });
        assert!(
            hint(&branch).contains(&format!("`git ls-remote --symref {word} HEAD`")),
            "{}",
            hint(&branch)
        );
    }
}

#[test]
fn a_removed_mirror_record_asks_only_for_the_command_again() {
    let failure = MxvFailure::from(multiverse::Error::MirrorFetchFailed {
        origin: Box::new(multiverse::RepoUrl::parse("https://example.invalid/acme/app").unwrap()),
        mirror: "/srv/mirror.git".into(),
        message: String::new(),
        record_removed: true,
    });
    assert_eq!(
        hint(&failure),
        "run the command again to fetch the mirror from its origin"
    );
}

#[test]
fn the_recovery_of_a_changed_host_key_never_tells_the_person_to_accept_it() {
    let changed = hint(&ssh_refused(SshRefusal::HostKeyChanged, None));
    assert!(!changed.contains("yes"), "{changed}");
    assert!(changed.contains("find out why"), "{changed}");
    assert!(
        changed.contains("`ssh-keygen -R git.example.com`"),
        "{changed}"
    );
    let unverified = hint(&ssh_refused(SshRefusal::HostKeyUnverified, None));
    assert!(
        unverified.contains("compare the fingerprint"),
        "{unverified}"
    );
}

#[test]
fn a_record_whose_state_changed_at_a_write_asks_for_the_command_again() {
    let failure = MxvFailure::from(multiverse::Error::StateChanged {
        name: "triage".parse().unwrap(),
    });

    assert_eq!(failure.code(), super::WORKSPACE_STATE_CHANGED);
    let Recovery::Hint(hint) = failure.recovery() else {
        panic!("{failure:?} offers no hint");
    };
    assert!(hint.contains("run the command again"), "{hint}");
}

#[test]
fn a_workspace_that_mxv_new_did_not_finish_names_mxv_remove_and_then_mxv_new() {
    let failure = MxvFailure::Creating {
        name: "triage".to_owned(),
    };

    assert_eq!(failure.code(), super::WORKSPACE_CREATING);
    let Recovery::Hint(hint) = failure.recovery() else {
        panic!("{failure:?} offers no hint");
    };
    assert!(hint.contains("`mxv remove triage`"), "{hint}");
    assert!(hint.contains("`mxv new`"), "{hint}");
}

#[test]
fn a_library_error_that_mxv_gives_no_recovery_of_its_own_offers_a_retry() {
    // `From` turns a missing record into a workspace that is not found, so
    // only a failure built by hand reaches the fallback arm.
    let failure = MxvFailure::Library(multiverse::Error::RecordMissing {
        name: "triage".parse().unwrap(),
    });

    assert_eq!(failure.recovery(), Recovery::Retry);
}

#[test]
fn a_library_error_that_mxv_gives_a_recovery_of_its_own_offers_that_recovery() {
    let failure = MxvFailure::Library(multiverse::Error::StateChanged {
        name: "triage".parse().unwrap(),
    });

    assert_ne!(failure.recovery(), Recovery::Retry);
}

/// Returns the area, the reason and the hint of the failure of a workspace
/// without a stable id beside an archive record, which is `readable` or not.
fn archive_unfinished(readable: bool) -> ((String, String), String) {
    let failure = MxvFailure::from(multiverse::Error::ArchiveUnfinished {
        name: "triage".parse().unwrap(),
        readable,
    });
    let Recovery::Hint(hint) = failure.recovery() else {
        panic!("{failure:?} offers no hint");
    };
    let code = failure.code();
    ((code.area().to_owned(), code.reason().to_owned()), hint)
}

#[test]
fn a_workspace_without_an_id_beside_an_older_unfinished_archive_names_mxv_archive() {
    let (code, hint) = archive_unfinished(true);
    assert_eq!(
        code,
        ("workspace".to_owned(), "archive_unfinished".to_owned())
    );
    assert!(hint.contains("`mxv archive triage`"), "{hint}");
}

#[test]
fn a_workspace_without_an_id_beside_an_unreadable_archive_record_names_mxv_remove() {
    let (code, hint) = archive_unfinished(false);
    assert_eq!(
        code,
        ("workspace".to_owned(), "archive_unfinished".to_owned())
    );
    assert!(hint.contains("`mxv remove triage`"), "{hint}");
    assert!(!hint.contains("`mxv archive triage`"), "{hint}");
}

#[test]
fn a_write_refused_for_a_mismatched_checkout_reads_as_a_defect_of_mxv_to_report() {
    let failure = MxvFailure::from(multiverse::Error::MismatchedCheckout {
        name: "triage".parse().unwrap(),
        folder: "app".to_owned(),
    });

    let code = failure.code();
    assert_eq!(code, super::WORKSPACE_MISMATCHED_CHECKOUT);
    assert_eq!(
        (code.area(), code.reason()),
        ("workspace", "mismatched_checkout")
    );
    assert_eq!(
        failure.to_string(),
        "the checkout app of the workspace triage does not match the workspace's kind, so mxv wrote nothing"
    );
    let Recovery::Hint(hint) = failure.recovery() else {
        panic!("{failure:?} offers no hint");
    };
    assert!(hint.contains("this is a defect of mxv"), "{hint}");
    assert!(hint.contains("report it"), "{hint}");
}

#[test]
fn a_lock_of_another_workspace_reads_as_a_defect_of_mxv_to_report() {
    let failure = MxvFailure::from(multiverse::Error::WrongLock {
        locked: "other".parse().unwrap(),
        acted_on: "triage".parse().unwrap(),
    });

    let code = failure.code();
    assert_eq!(code, super::WORKSPACE_WRONG_LOCK);
    assert_eq!((code.area(), code.reason()), ("workspace", "wrong_lock"));
    let Recovery::Hint(hint) = failure.recovery() else {
        panic!("{failure:?} offers no hint");
    };
    assert!(hint.contains("this is a defect of mxv"), "{hint}");
}

#[test]
fn archives_of_another_host_read_as_a_defect_of_mxv_to_report() {
    let failure = MxvFailure::from(multiverse::Error::HostMismatch {
        workspaces: multiverse::HostName::new("example").unwrap(),
        archives: multiverse::HostName::new("mxv").unwrap(),
    });

    let code = failure.code();
    assert_eq!(code, super::WORKSPACE_HOST_MISMATCH);
    assert_eq!((code.area(), code.reason()), ("workspace", "host_mismatch"));
    let Recovery::Hint(hint) = failure.recovery() else {
        panic!("{failure:?} offers no hint");
    };
    assert!(hint.contains("this is a defect of mxv"), "{hint}");
}

#[test]
fn shown_writes_an_absolute_or_relative_path_as_it_was_given() {
    use std::path::Path;

    assert_eq!(super::shown(Path::new("/srv/ws/triage")), "/srv/ws/triage");
    assert_eq!(super::shown(Path::new("ws/./triage/")), "ws/./triage/");
    assert_eq!(super::shown(Path::new("")), "");
}

#[test]
fn shown_writes_bytes_of_a_path_that_are_not_utf_8_as_the_replacement_character() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt as _;
    use std::path::Path;

    let path = Path::new(OsStr::from_bytes(b"/srv/\xffws"));
    assert_eq!(super::shown(path), "/srv/\u{fffd}ws");
}

/// Returns each refusal of a removal of `triage` with the flags of `allow`
/// whose cause the person repairs first, with the text of that repair.
fn repairable_refusals(allow: Allow) -> [(MxvFailure, &'static str); 6] {
    let name = || "triage".to_owned();
    [
        (
            MxvFailure::Dirty {
                name: name(),
                changes: vec!["notes.md".to_owned()],
                allow,
            },
            "commit, stash or delete the changes",
        ),
        (
            MxvFailure::IgnoredFiles {
                name: name(),
                paths: vec![".env".to_owned()],
                warnings: Vec::new(),
                allow,
            },
            "move the ignored files you want to keep out of the checkout",
        ),
        (
            MxvFailure::StrayCommits {
                name: name(),
                path: "/w/app".into(),
                commits: 1,
                allow,
            },
            "keep the commits on a branch with `git -C /w/app switch -c <BRANCH>`",
        ),
        (
            MxvFailure::Locked {
                name: name(),
                repository: "/r/app".into(),
                path: "/w/app".into(),
                reason: "in use".to_owned(),
                allow,
            },
            "when nothing else uses the checkout, unlock it with `git -C /r/app worktree unlock /w/app`",
        ),
        (
            MxvFailure::Unpushed {
                name: name(),
                path: "/w/app".into(),
                commits: 1,
                fetched_ago: None,
                allow,
            },
            "push the branches with `git -C /w/app push origin HEAD`; a tag is cleared only by a later workspace of the repository, and a note never",
        ),
        (
            MxvFailure::Stashed {
                name: name(),
                path: "/w/app".into(),
                stashes: 1,
                allow,
            },
            "apply or drop the stash entries with `git -C /w/app stash pop` or `git -C /w/app stash drop`",
        ),
    ]
}

#[test]
fn a_refused_removal_runs_again_after_its_repair_with_the_flags_given_and_yes() {
    let forced = Allow {
        discard_changes: true,
        ..Allow::default()
    };
    for (allow, flags) in [
        (Allow::default(), &["--yes"][..]),
        (forced, &["--force", "--yes"][..]),
    ] {
        for (failure, repair) in repairable_refusals(allow) {
            let words: Vec<String> = ["remove", "triage"]
                .iter()
                .chain(flags)
                .map(|&word| word.to_owned())
                .collect();
            assert_eq!(
                failure.recovery(),
                Recovery::after(repair, Then::Run(Call::typed(words))),
                "{failure:?}"
            );
        }
    }
}

#[test]
fn an_add_to_a_workspace_of_git_worktrees_offers_a_new_workspace() {
    let failure = MxvFailure::Worktrees {
        name: "triage".to_owned(),
    };

    assert_eq!(
        failure.to_string(),
        "the workspace triage holds git worktrees, and mxv adds checkouts only to a workspace of clones, so create one with every repository"
    );
    assert_eq!(
        crate::command::testing::run_line(&failure.recovery()),
        "`mxv new <NAME> --repo <PATH|ORIGIN>`"
    );
}
