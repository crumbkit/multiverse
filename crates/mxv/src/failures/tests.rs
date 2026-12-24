use crumbkit::{Call, Failure as _, Recovery, Then};
use multiverse::{Allow, SshRefusal};

use super::{
    MxvFailure, RESTORE_CHANGED, RESTORE_STOPPED_HOLDS_OTHER_FILES, SSH_AUTHENTICATION_FAILED,
    SSH_HOST_KEY_CHANGED, SSH_HOST_KEY_UNVERIFIED, WORKSPACE_NOT_FOUND,
};
use crate::command::testing::{program_line, run_line};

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
    assert_eq!(failure.recovery(), Recovery::Retry);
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
        failure.recovery(),
        Recovery::after(
            "move or delete the entries mine.txt, notes of /work/triage, which the stopped restore did not make",
            Then::Retry
        )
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

/// Returns the repair of `failure`'s recovery, after which the same command
/// runs again.
fn repair(failure: &MxvFailure) -> String {
    let Recovery::After {
        repair,
        then: Then::Retry,
    } = failure.recovery()
    else {
        panic!("{failure:?} offers no repair before the same command");
    };
    repair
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
        assert!(repair(&failure).contains("git.example.com"), "{failure:?}");
    }
    let unverified = repair(&ssh_refused(SshRefusal::HostKeyUnverified, Some(2222)));
    assert!(
        unverified.contains("`ssh -p 2222 git@git.example.com`"),
        "{unverified}"
    );
    let changed = repair(&ssh_refused(SshRefusal::HostKeyChanged, Some(2222)));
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
            repair(&failure).contains(words),
            "{login}: {}",
            repair(&failure)
        );
    }
}

#[test]
fn a_command_in_a_fetch_recovery_holds_an_origin_only_when_a_shell_reads_it_as_written() {
    for (origin, word) in [
        (
            "https://example.invalid/acme/app",
            Some("https://example.invalid/acme/app"),
        ),
        ("ssh://a;id@example.invalid/acme/app", None),
        ("https://example.invalid/acme/$(id)", None),
        (
            "git@git.sr.ht:~someone/app",
            Some("'git@git.sr.ht:~someone/app'"),
        ),
    ] {
        let origin = Box::new(multiverse::RepoUrl::parse(origin).unwrap());
        let fetch = MxvFailure::from(multiverse::Error::MirrorFetchFailed {
            origin: origin.clone(),
            mirror: "/srv/mirror.git".into(),
            message: String::new(),
            record_removed: false,
        });
        let branch = MxvFailure::from(multiverse::Error::OriginNoBranch {
            origin,
            mirror: "/srv/mirror.git".into(),
        });
        let Some(word) = word else {
            for failure in [&fetch, &branch] {
                assert!(!repair(failure).contains('`'), "{failure:?}");
                assert!(failure.alternatives().is_empty(), "{failure:?}");
            }
            continue;
        };
        for (failure, line) in [
            (&fetch, format!("`git ls-remote {word}`")),
            (&branch, format!("`git ls-remote --symref {word} HEAD`")),
        ] {
            assert_eq!(program_line(&failure.recovery(), "git"), line);
            let [
                Recovery::After {
                    then: Then::Retry, ..
                },
            ] = failure.alternatives()[..]
            else {
                panic!("{failure:?} offers no repair after the check");
            };
        }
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
    assert_eq!(failure.recovery(), Recovery::Retry);
    assert!(failure.alternatives().is_empty(), "{failure:?}");
}

#[test]
fn the_recovery_of_a_changed_host_key_never_tells_the_person_to_accept_it() {
    let changed = repair(&ssh_refused(SshRefusal::HostKeyChanged, None));
    assert!(!changed.contains("yes"), "{changed}");
    assert!(changed.contains("find out why"), "{changed}");
    assert!(
        changed.contains("`ssh-keygen -R git.example.com`"),
        "{changed}"
    );
    let unverified = repair(&ssh_refused(SshRefusal::HostKeyUnverified, None));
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
    assert_eq!(failure.recovery(), Recovery::Retry);
}

#[test]
fn a_workspace_that_mxv_new_did_not_finish_runs_its_removal_without_yes() {
    let failure = MxvFailure::Creating {
        name: "triage".to_owned(),
    };

    assert_eq!(failure.code(), super::WORKSPACE_CREATING);
    assert_eq!(run_line(&failure.recovery()), "`mxv remove triage`");
}

#[test]
fn a_library_error_that_no_command_reaches_reads_as_a_defect_of_mxv_to_report() {
    // `From` turns a missing record into a workspace that is not found, so
    // only a failure built by hand reaches this arm.
    let failure = MxvFailure::Library(multiverse::Error::RecordMissing {
        name: "triage".parse().unwrap(),
    });

    let Recovery::Hint(hint) = failure.recovery() else {
        panic!("{failure:?} offers no hint");
    };
    assert!(hint.contains("this is a defect of mxv"), "{hint}");
}

/// Returns the failure of a workspace without a stable id beside an archive
/// record, which is `readable` or not.
fn archive_unfinished(readable: bool) -> MxvFailure {
    MxvFailure::from(multiverse::Error::ArchiveUnfinished {
        name: "triage".parse().unwrap(),
        readable,
    })
}

#[test]
fn a_workspace_without_an_id_beside_an_older_archive_runs_an_archive_or_leaves_a_person_the_removal()
 {
    for (readable, first) in [
        (true, "`mxv archive --workspace triage`"),
        (false, "`mxv list --archived`"),
    ] {
        let failure = archive_unfinished(readable);
        assert_eq!(failure.code(), super::WORKSPACE_ARCHIVE_UNFINISHED);
        assert_eq!(run_line(&failure.recovery()), first);
        assert_eq!(
            failure.alternatives(),
            [Recovery::Terminal(
                Call::new(&["remove"]).value("name", "triage")
            )]
        );
    }
}

#[test]
fn a_removal_of_a_workspace_in_use_stops_the_process_first_and_forces_last() {
    let failure = MxvFailure::RemoveInUse {
        name: "triage".to_owned(),
        reason: "the process 7 works in it".to_owned(),
        allow: Allow {
            delete_unmerged: true,
            ..Allow::default()
        },
    };

    assert_eq!(
        crate::command::testing::advice(&failure.recovery()),
        "stop that process or move it out of the workspace"
    );
    assert_eq!(
        run_line(&failure.recovery()),
        "`mxv remove triage --delete-unmerged --yes`"
    );
    let [forced] = failure.alternatives().try_into().unwrap();
    assert_eq!(
        crate::command::testing::advice(&forced),
        "check that the workspace holds no uncommitted change, stash or ignored file that you want to keep, because the command deletes them"
    );
    assert_eq!(
        run_line(&forced),
        "`mxv remove triage --force --delete-unmerged --yes`"
    );
}

#[test]
fn a_repair_that_deletes_data_comes_after_the_one_that_keeps_it() {
    let path = || std::path::PathBuf::from("/s/triage.json");
    let corrupt = multiverse::Error::CorruptRecord {
        path: path(),
        source: serde_json::from_str::<u8>("x").unwrap_err(),
    };
    let mismatched = multiverse::Error::MismatchedRecord {
        path: path(),
        name: "other".to_owned(),
    };
    for (failure, keeps, deletes) in [
        (
            MxvFailure::from(corrupt),
            "repair /s/triage.json",
            "delete /s/triage.json, which makes mxv forget that workspace",
        ),
        (
            MxvFailure::from(mismatched),
            "rename /s/triage.json to the name that it holds",
            "delete /s/triage.json, which makes mxv forget that workspace",
        ),
        (
            MxvFailure::ConfigUnreadable {
                path: path(),
                source: std::io::Error::other("denied"),
            },
            "make /s/triage.json a readable file",
            "remove /s/triage.json",
        ),
        (
            MxvFailure::PartlyCleaned {
                name: "triage".to_owned(),
                path: path(),
                deleted: Vec::new(),
                failed: Vec::new(),
                freed: 0,
            },
            "give the directory /s write permission",
            "delete /s/triage.json yourself",
        ),
    ] {
        assert_eq!(failure.recovery(), Recovery::after(keeps, Then::Retry));
        assert_eq!(
            failure.alternatives(),
            [Recovery::after(deletes, Then::Retry)]
        );
    }
}

#[test]
fn a_clean_without_a_limit_offers_a_dry_run_of_every_workspace_with_the_flags_given() {
    for (idle, disposable, runs) in [
        (None, false, "`mxv clean --all --dry-run`"),
        (
            Some(std::time::Duration::from_secs(7200)),
            true,
            "`mxv clean --all --idle 7200s --disposable --dry-run`",
        ),
    ] {
        let failure = MxvFailure::NoLimit {
            path: "/c/config.toml".into(),
            idle,
            disposable,
        };
        assert_eq!(
            repair(&failure),
            "set `max_disposable = \"50GiB\"` in /c/config.toml"
        );
        let [shows] = failure.alternatives().try_into().unwrap();
        assert_eq!(run_line(&shows), runs);
    }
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
        run_line(&failure.recovery()),
        "`mxv new <NAME> --repo <PATH|ORIGIN>`"
    );
}

#[test]
fn a_checkout_that_needs_its_repository_and_a_manifest_asks_for_both_before_one_command() {
    let failure = MxvFailure::Incomplete {
        name: "triage".to_owned(),
        folder: "web".to_owned(),
        repository: "/r/web".into(),
        resume: Box::new(super::add::Resume {
            repo: Some("/r/web".into()),
            gone: Some("/r/web".into()),
            manifest: Some(("/w/triage/mxv.toml".into(), "api".to_owned())),
        }),
    };

    let repair = crate::command::testing::advice(&failure.recovery());
    assert!(
        repair.starts_with("put the repository /r/web back, because mxv resumes the checkout only from there; write the workspace manifest"),
        "{repair}"
    );
    assert_eq!(
        run_line(&failure.recovery()),
        "`mxv add --workspace triage --repo /r/web --as web --manifest <FILE>`"
    );
}
