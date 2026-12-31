use std::path::Path;

use crumbkit::{Call, Failure as _, Recovery, Then};
use multiverse::{Allow, Files, HeldBy, HeldCommit, HeldCommits, SshRefusal, Unread};

use super::{
    MxvFailure, RESTORE_CHANGED, RESTORE_STOPPED_HOLDS_OTHER_FILES, RemoveFlags,
    SSH_AUTHENTICATION_FAILED, SSH_HOST_KEY_CHANGED, SSH_HOST_KEY_UNVERIFIED, Unpushed,
    WORKSPACE_NOT_FOUND,
};
use crate::archive::failure::Given;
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
        given: Given::all(false),
    };

    assert_eq!(failure.code(), RESTORE_CHANGED);
    assert_eq!(
        failure.to_string(),
        "the records of triage changed after mxv asked, so mxv changed nothing"
    );
    let Recovery::After {
        then: Then::Run(call),
        ..
    } = &failure.recovery()
    else {
        panic!("{failure:?} offers no call");
    };
    let words = [
        "restore",
        "triage",
        "--force",
        "--from-origin",
        "--delete-volumes",
    ];
    let words = |last: &[&str]| {
        Call::typed(
            words
                .iter()
                .chain(last)
                .map(|&word| word.to_owned())
                .collect(),
        )
    };
    assert_eq!(*call, words(&["--dry-run"]));
    // The caller has not seen the archive that is there now.
    let [Recovery::After { then, .. }] = &failure.alternatives()[..] else {
        panic!("{failure:?} leaves a person no restore");
    };
    assert_eq!(*then, Then::Terminal(words(&[])));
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
        "a stopped restore of triage made the directory \"/work/triage\", which now holds entries that the restore did not make, so mxv deleted nothing and kept the record of what the restore made: \"mine.txt\", \"notes\""
    );
    assert_eq!(
        failure.recovery(),
        Recovery::after(
            "move the entries that this error lists away from \"/work/triage\", because the stopped restore did not make them",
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
fn the_recovery_of_a_refused_key_names_ssh_g_for_the_host_and_never_ssh_add() {
    let refused = repair(&ssh_refused(SshRefusal::AuthenticationFailed, None));
    assert_eq!(
        refused,
        "run `ssh -G git@git.example.com` to see which agent ssh uses for \"git.example.com\": its `identityagent` line names the agent's socket, `identityagent none` means ssh uses only the key files that its `identityfile` lines name, and no `identityagent` line means ssh uses the agent that SSH_AUTH_SOCK names; let a person check that this agent is unlocked and holds a key that \"git.example.com\" accepts, and approve the agent's prompt if it shows one"
    );
    let on_a_port = repair(&ssh_refused(SshRefusal::AuthenticationFailed, Some(2222)));
    assert!(
        on_a_port.contains("`ssh -G -p 2222 git@git.example.com`"),
        "{on_a_port}"
    );
    for text in [refused, on_a_port] {
        for word in ["ssh-add", "load"] {
            assert!(!text.contains(word), "{word}: {text}");
        }
    }
}

#[test]
fn a_command_in_an_ssh_recovery_holds_a_login_only_when_a_shell_reads_it_as_written() {
    for (login, word) in [
        (
            "first.last@corp.invalid@example.invalid",
            "first.last@corp.invalid@example.invalid",
        ),
        ("git@[::1]", "git@::1"),
        ("a;id@example.invalid", "example.invalid"),
        ("$(id)@example.invalid", "example.invalid"),
        ("git@$(id)", "<HOST>"),
        ("git@-oProxyCommand=id", "<HOST>"),
    ] {
        for (refusal, command) in [
            (SshRefusal::AuthenticationFailed, "ssh -G"),
            (SshRefusal::HostKeyUnverified, "ssh"),
        ] {
            let failure = MxvFailure::from(multiverse::Error::SshRefused {
                remote: Box::new(
                    multiverse::RepoUrl::parse("ssh://git@example.invalid/a").unwrap(),
                ),
                login: login.to_owned(),
                port: None,
                refusal,
                message: String::new(),
            });
            let text = repair(&failure);
            assert!(
                text.contains(&format!("`{command} {word}`")),
                "{login}: {text}"
            );
            assert_eq!(
                text.contains("replacing <HOST> with the host that the error names"),
                word == "<HOST>",
                "{login}: {text}"
            );
        }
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
        let [removal] = failure.alternatives().try_into().unwrap();
        assert_eq!(person_line(&removal), "`mxv remove triage`");
    }
}

/// Returns the command line that `step` leaves to a person in a terminal,
/// between backticks.
fn person_line(step: &Recovery) -> String {
    let Recovery::After {
        repair,
        then: Then::Terminal(call),
    } = step
    else {
        panic!("{step:?} is no step for a person")
    };
    assert!(repair.contains("because the command deletes"), "{repair}");
    run_line(&Recovery::Run(call.clone()))
}

#[test]
fn a_removal_of_a_workspace_in_use_stops_the_process_first_and_leaves_force_to_a_person() {
    let failure = MxvFailure::RemoveInUse {
        name: "triage".to_owned(),
        reason: "the process 7 works in it".to_owned(),
        flags: flags(false, true, false),
    };

    assert_eq!(
        failure.recovery(),
        Recovery::after(
            "stop that process or move it out of the workspace",
            Then::Retry
        )
    );
    let [forced] = failure.alternatives().try_into().unwrap();
    assert_eq!(
        person_line(&forced),
        "`mxv remove triage --force --delete-unmerged`"
    );
    let text = crate::command::testing::advice(&forced);
    for goes in [
        "each uncommitted change, stash and ignored file",
        "each commit that only the workspace holds",
        "service data",
        "login Keychain",
        "which a person may have written",
        "skip-worktree",
    ] {
        assert!(text.contains(goes), "{goes}: {text}");
    }
}

#[test]
fn a_file_that_mxv_cannot_use_is_repaired_or_moved_away_and_never_deleted() {
    let path = || std::path::PathBuf::from("/s/triage.json");
    let corrupt = multiverse::Error::CorruptRecord {
        path: path(),
        source: serde_json::from_str::<u8>("x").unwrap_err(),
    };
    let mismatched = multiverse::Error::MismatchedRecord {
        path: path(),
        name: "other".to_owned(),
    };
    for (failure, keeps, moves) in [
        (
            MxvFailure::from(corrupt),
            "repair \"/s/triage.json\"",
            "move \"/s/triage.json\" to another directory, which makes mxv forget that workspace",
        ),
        (
            MxvFailure::from(mismatched),
            "rename \"/s/triage.json\" to the name that it holds",
            "move \"/s/triage.json\" to another directory, which makes mxv forget that workspace",
        ),
        (
            MxvFailure::ConfigUnreadable {
                path: path(),
                source: std::io::Error::other("denied"),
            },
            "make \"/s/triage.json\" a readable file",
            "move \"/s/triage.json\" to another directory, so that mxv uses its defaults",
        ),
        (
            MxvFailure::PartlyCleaned {
                name: "triage".to_owned(),
                path: path(),
                deleted: Vec::new(),
                failed: Vec::new(),
                freed: 0,
            },
            "give the directory that holds the path that this error names write permission",
            "move the path that this error names to another directory",
        ),
    ] {
        assert_eq!(failure.recovery(), Recovery::after(keeps, Then::Retry));
        assert_eq!(
            failure.alternatives(),
            [Recovery::after(moves, Then::Retry)]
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
            "set `max_disposable = \"50GiB\"` in \"/c/config.toml\""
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
        "the checkout \"app\" of the workspace triage does not match the workspace's kind, so mxv wrote nothing"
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

/// Returns the flags of a removal.
fn flags(force: bool, delete_unmerged: bool, delete_volumes: bool) -> RemoveFlags {
    RemoveFlags {
        allow: Allow {
            discard_changes: force,
            delete_unmerged,
        },
        delete_volumes,
        dry_run: false,
    }
}

/// Returns each refusal of a removal of `triage` with `flags` whose cause the
/// person repairs first, with a part of the text of that repair and the flag
/// of the removal that loses the cause, when one does.
fn repairable_refusals(
    flags: RemoveFlags,
) -> Vec<(MxvFailure, &'static str, Option<&'static str>)> {
    let name = || "triage".to_owned();
    let stray = |gone| MxvFailure::StrayCommits {
        name: name(),
        path: "/w/app".into(),
        gone,
        commits: 1,
        flags,
    };
    let locked = |gone| MxvFailure::Locked {
        name: name(),
        repository: "/r/app".into(),
        path: "/w/app".into(),
        gone,
        reason: "in use".to_owned(),
    };
    vec![
        (
            MxvFailure::Dirty {
                name: name(),
                changes: vec!["notes.md".to_owned()],
                uncounted_submodule: false,
                flags,
                archives: None,
            },
            "commit each change, or move it out",
            Some("--force"),
        ),
        (
            MxvFailure::IgnoredFiles {
                name: name(),
                paths: vec![".env".to_owned()],
                warnings: Vec::new(),
                flags,
                archives: None,
            },
            "move each ignored file",
            Some("--force"),
        ),
        (
            stray(false),
            "with `git -C /w/app switch -c <BRANCH>`",
            Some("--delete-unmerged"),
        ),
        (
            stray(true),
            "put the checkout's directory \"/w/app\" back",
            Some("--delete-unmerged"),
        ),
        (
            locked(false),
            "whose directory is there, unlock it with `git -C /r/app worktree unlock /w/app`",
            None,
        ),
        (
            locked(true),
            "put the checkout's directory \"/w/app\" back",
            None,
        ),
        (
            MxvFailure::Unpushed {
                name: name(),
                path: "/w/app".into(),
                work: Box::new(Unpushed {
                    commits: 1,
                    ..Unpushed::default()
                }),
                flags,
                archives: None,
            },
            "with `git -C /w/app push origin HEAD`",
            Some("--delete-unmerged"),
        ),
        (
            MxvFailure::Stashed {
                name: name(),
                path: "/w/app".into(),
                stashes: 1,
                flags,
                archives: None,
            },
            "with `git -C /w/app stash pop --index`",
            Some("--force"),
        ),
    ]
}

#[test]
fn a_refused_removal_offers_the_archive_first_only_when_it_would_run() {
    let output = vec!["app: test-results/".to_owned()];
    for archives in [None, Some(Vec::new()), Some(output)] {
        let failure = MxvFailure::IgnoredFiles {
            name: "triage".to_owned(),
            paths: vec![".env".to_owned()],
            warnings: Vec::new(),
            flags: flags(false, false, false),
            archives: archives.clone(),
        };
        let archive = Recovery::Run(crate::calls::archive("triage"));
        assert_eq!(failure.recovery() == archive, archives.is_some());
        let message = failure.to_string();
        let offers = message.contains("an archive of the workspace keeps");
        assert_eq!(offers, archives.is_some(), "{message}");
        let all = message.contains("keeps all of it");
        assert_eq!(all, archives == Some(Vec::new()), "{message}");
        let deletes = message.contains("deletes the browser-test output \"app: test-results/\"");
        assert_eq!(deletes, archives.is_some() && !all, "{message}");
    }
}

#[test]
fn a_refused_removal_runs_again_after_its_repair_and_a_person_loses_the_cause() {
    for flags in [flags(false, false, false), flags(true, true, true)] {
        for (failure, starts, flag) in repairable_refusals(flags) {
            assert!(repair(&failure).contains(starts), "{failure:?}");
            let others = failure.alternatives();
            let Some(flag) = flag else {
                assert!(others.is_empty(), "{failure:?}");
                continue;
            };
            let [person] = others.try_into().unwrap();
            let line = person_line(&person);
            assert!(line.contains(flag), "{line}");
            assert_eq!(
                line.contains("--delete-volumes"),
                flags.delete_volumes,
                "{line}"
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
        "`mxv new <NAME> --repo <PATH|ORIGIN> --no-sweep`"
    );
}

#[test]
fn a_checkout_that_needs_its_repository_and_a_manifest_asks_for_both_before_one_command() {
    let failure = MxvFailure::Incomplete {
        name: "triage".to_owned(),
        folder: "web".to_owned(),
        repository: "/r/web".into(),
        resume: Box::new(super::add::Resume {
            branch: None,
            repo: Some("/r/web".into()),
            gone: Some("/r/web".into()),
            manifest: Some(("/w/triage/mxv.toml".into(), "api".to_owned())),
        }),
    };

    let repair = crate::command::testing::advice(&failure.recovery());
    assert!(
        repair.starts_with("put the repository \"/r/web\" back, because mxv resumes the checkout only from there; write the workspace manifest"),
        "{repair}"
    );
    assert_eq!(
        run_line(&failure.recovery()),
        "`mxv add --workspace triage --repo /r/web --as web --manifest <FILE>`"
    );
}

/// Returns `count` changes, `?? 1` first.
fn changes(count: usize) -> Vec<String> {
    (1..=count).map(|item| format!("app: ?? {item}")).collect()
}

#[test]
fn a_refusal_for_changes_or_ignored_files_names_the_first_ten_and_counts_the_others() {
    let named = |items: Vec<String>| {
        let dirty = MxvFailure::Dirty {
            name: "triage".to_owned(),
            changes: items.clone(),
            uncounted_submodule: false,
            flags: flags(false, false, false),
            archives: None,
        };
        let ignored = MxvFailure::IgnoredFiles {
            name: "triage".to_owned(),
            paths: items,
            warnings: Vec::new(),
            flags: flags(false, false, false),
            archives: None,
        };
        [dirty.to_string(), ignored.to_string()]
    };
    for text in named(changes(2)) {
        assert!(text.ends_with(r#": "app: ?? 1", "app: ?? 2""#), "{text}");
    }
    for text in named(changes(12)) {
        assert!(text.contains(" 12 "), "{text}");
        assert!(text.ends_with(r#""app: ?? 10" and 2 more"#), "{text}");
    }
}

#[test]
fn a_refusal_for_unpushed_commits_names_a_linked_worktree_and_an_unread_submodule() {
    let refused = |commits, worktrees, unread| MxvFailure::Unpushed {
        name: "triage".to_owned(),
        path: "/w/app".into(),
        work: Box::new(Unpushed {
            commits,
            worktrees,
            unread,
            ..Unpushed::default()
        }),
        flags: flags(true, false, false),
        archives: None,
    };
    let linked = refused(1, vec!["/w/linked".to_owned()], Vec::new()).to_string();
    assert!(linked.contains("holds 1 commit"), "{linked}");
    assert!(linked.contains(r#""/w/linked""#), "{linked}");
    let unread = refused(0, Vec::new(), vec![Unread::Submodule]).to_string();
    assert!(!unread.contains("0 commits"), "{unread}");
    assert!(
        unread.contains("a submodule that git cannot read"),
        "{unread}"
    );
    let both = refused(2, Vec::new(), vec![Unread::Submodule]).to_string();
    assert!(both.contains("holds 2 commits"), "{both}");
    assert!(both.contains("a submodule that git cannot read"), "{both}");
    // The step speaks of such a submodule only when there is one.
    for unread in [Vec::new(), vec![Unread::Submodule]] {
        let has = !unread.is_empty();
        let steps = refused(1, Vec::new(), unread).alternatives();
        let says = format!("{steps:?}").contains("git cannot read");
        assert_eq!(says, has, "{steps:?}");
    }
}

#[test]
fn a_refusal_says_why_mxv_does_not_read_a_submodule_and_what_to_do() {
    let told = |unread: Unread| {
        let failure = MxvFailure::Unpushed {
            name: "fix".to_owned(),
            path: "/work/fix/app".into(),
            work: Box::new(Unpushed {
                unread: vec![unread],
                ..Unpushed::default()
            }),
            flags: flags(true, false, false),
            archives: None,
        };
        (failure.to_string(), repair(&failure))
    };
    let own = |path: &str, around: Option<&str>| {
        told(Unread::SubmoduleOwnGitDir {
            path: path.to_owned(),
            around: around.map(str::to_owned),
        })
    };
    let says = r#"has a submodule that mxv cannot read, because "lib" keeps its git directory in its own folder, so mxv cannot tell which changes it holds"#;
    let (text, step) = own("lib", Some(""));
    assert!(text.ends_with(says), "{text}");
    let first = r#"open "/work/fix/app/lib/.git/config" in an editor, read each hook in "/work/fix/app/lib/.git/hooks", and do both for each submodule inside it, because the command makes that config and those hooks part of the checkout, and git runs the hooks and the programs that the config names. When you know each of them, run `git -C /work/fix/app -c core.fsmonitor=false submodule absorbgitdirs -- lib`, which moves the git directory to where the checkout keeps the others. Or move the submodule out of the workspace"#;
    assert!(step.starts_with(first), "{step}");
    let (_, inner) = own("outer/lib", Some("outer/"));
    let command =
        "`git -C /work/fix/app/outer -c core.fsmonitor=false submodule absorbgitdirs -- lib`";
    assert!(inner.contains(command), "{inner}");

    let elsewhere = told(Unread::SubmoduleElsewhere("lib".to_owned()));
    let says = r#"because the git directory of "lib" is outside the checkout's, so"#;
    assert!(elsewhere.0.contains(says), "{}", elsewhere.0);
    for (_, step) in [own("lib", None), elsewhere] {
        let out = r#"move the submodule "/work/fix/app/lib" out of the workspace"#;
        assert!(step.starts_with(out), "{step}");
        assert!(!step.contains("absorbgitdirs"), "{step}");
    }

    let (text, step) = told(Unread::SubmoduleReplaced {
        path: "lib".to_owned(),
        kept: "/work/fix/app/.git/modules/lib".into(),
    });
    let says = r#"because the folder "lib" holds another repository than the checkout expects, so"#;
    assert!(text.contains(says), "{text}");
    let compare = r#"run no git command in the folder "/work/fix/app/lib", because it holds another repository, whose config and hooks git would use; compare its files with what the git directory that the checkout keeps for the submodule holds, "/work/fix/app/.git/modules/lib", and move the folder out of the workspace"#;
    assert!(step.starts_with(compare), "{step}");
    assert!(!step.contains("absorbgitdirs"), "{step}");
}

#[test]
fn a_refusal_for_unpushed_commits_names_the_first_ten_with_what_holds_each() {
    let refused = |in_worktree| {
        let commits = (1..=12).map(|number| HeldCommit {
            commit: number.to_string(),
            holder: Some("refs/backup/x".to_owned()),
        });
        let failure = MxvFailure::Unpushed {
            name: "triage".to_owned(),
            path: "/w/app".into(),
            work: Box::new(Unpushed {
                in_worktree,
                commits: 12,
                held: vec![held(HeldBy::Checkout, "", commits.collect())],
                ..Unpushed::default()
            }),
            flags: flags(true, false, false),
            archives: None,
        };
        failure.to_string()
    };
    let clone = refused(false);
    assert!(clone.starts_with("the clone "), "{clone}");
    assert!(
        clone.contains(r#"; origin lacks "1 in refs/backup/x", "#),
        "{clone}"
    );
    assert!(
        clone.ends_with(r#""10 in refs/backup/x" and 2 more"#),
        "{clone}"
    );
    let worktree = refused(true);
    assert!(worktree.starts_with("the checkout "), "{worktree}");
    assert!(
        worktree.contains("12 commits that origin did not hold in its submodules"),
        "{worktree}"
    );
}

/// Returns `commits` of the repository at `path` of the checkout `/w/app`, which
/// has the remote `origin`.
fn held(by: HeldBy, path: &str, commits: Vec<HeldCommit>) -> HeldCommits {
    HeldCommits {
        by,
        path: path.to_owned(),
        files: Files::Present,
        dir: Path::new("/w/app").join(path),
        commits,
        remote: Some("origin".to_owned()),
    }
}

/// Returns the repairs of a refused removal of `/w/app` for `held`.
fn repairs_of(held: Vec<HeldCommits>) -> Vec<String> {
    let failure = MxvFailure::Unpushed {
        name: "triage".to_owned(),
        path: "/w/app".into(),
        work: Box::new(Unpushed {
            commits: held.iter().map(HeldCommits::count).sum(),
            held,
            ..Unpushed::default()
        }),
        flags: flags(true, false, false),
        archives: None,
    };
    let mut steps = vec![failure.recovery()];
    steps.extend(failure.alternatives());
    // A person takes the last step.
    steps.pop();
    steps.iter().map(crate::command::testing::advice).collect()
}

/// Returns a commit that the reference `holder` holds.
fn on(holder: &str) -> HeldCommit {
    HeldCommit {
        commit: "1a2b3c4d5e6f7a8b".to_owned(),
        holder: Some(holder.to_owned()),
    }
}

#[test]
fn a_repair_of_unpushed_commits_names_the_folder_and_what_holds_them() {
    let library = |holders: &[&str]| {
        let commits = holders.iter().map(|holder| on(holder)).collect();
        held(HeldBy::Repository, "library", commits)
    };
    for (holders, command) in [
        (&["refs/heads/fix"][..], "push origin fix"),
        (
            &["refs/heads/b", "refs/heads/a", "refs/heads/a"],
            "push origin a b",
        ),
        // Git reads the one as an option, and pushes the other by force.
        (&["refs/heads/-f"], "push origin <BRANCH>"),
        (&["refs/heads/+fix"], "push origin <BRANCH>"),
        (&["refs/tags/v1"], "branch <NAME> 1a2b3c4d5e6f"),
        (&["HEAD", "refs/tags/v1"], "branch <NAME> <COMMIT>"),
    ] {
        let repairs = repairs_of(vec![library(holders)]);
        let [repair] = &repairs[..] else {
            panic!("{repairs:?}");
        };
        let command = format!("`git -C /w/app/library {command}`");
        assert!(repair.contains(&command), "{repair}");
        let tag = holders.contains(&"refs/tags/v1");
        assert_eq!(repair.contains("pushed tag"), tag, "{repair}");
    }
}

#[test]
fn unpushed_commits_get_a_repair_for_each_kind_of_repository() {
    let branch = || vec![on("refs/heads/fix")];
    let mut stranded = held(HeldBy::Repository, "sketch", branch());
    stranded.remote = None;
    let repairs = repairs_of(vec![
        held(HeldBy::Checkout, "", branch()),
        held(HeldBy::Submodule, "shelf", branch()),
        held(HeldBy::Repository, "library", branch()),
        stranded,
    ]);
    let [own, inner, moved] = &repairs[..] else {
        panic!("{repairs:?}");
    };
    assert!(own.contains("`git -C /w/app push origin HEAD`"), "{own}");
    let push = "`git -C <FOLDER> push <REMOTE> <BRANCH>`";
    assert!(inner.contains(push), "{inner}");
    assert!(moved.contains("move \"/w/app/sketch\" out"), "{moved}");
}

/// Returns the submodule `lib` of `/w/app`, whose folder holds another
/// repository, with `commits` in the git directory that the checkout keeps.
fn replaced(commits: Vec<HeldCommit>) -> HeldCommits {
    HeldCommits {
        files: Files::Replaced,
        dir: "/w/app/.git/modules/lib".into(),
        ..held(HeldBy::Submodule, "lib", commits)
    }
}

#[test]
fn a_repair_for_a_submodule_with_another_repository_runs_in_the_git_directory_of_the_checkout() {
    let start = "git -C /w/app/.git/modules/lib --work-tree=.";
    for (holder, command) in [
        ("refs/heads/fix", "push origin fix"),
        ("refs/tags/v1", "branch <NAME> 1a2b3c4d5e6f"),
    ] {
        let repairs = repairs_of(vec![replaced(vec![on(holder)])]);
        let [repair] = &repairs[..] else {
            panic!("{repairs:?}");
        };
        assert!(repair.contains(&format!("`{start} {command}`")), "{repair}");
    }
    for holder in ["refs/heads/fix", "refs/tags/v1"] {
        let shelf = held(HeldBy::Submodule, "shelf", vec![on(holder)]);
        let repairs = repairs_of(vec![replaced(vec![on(holder)]), shelf]);
        let [repair] = &repairs[..] else {
            panic!("{repairs:?}");
        };
        let says = r#"<FOLDER> is never that folder but the git directory that the checkout keeps: "/w/app/.git/modules/lib""#;
        assert!(repair.contains(says), "{repair}");
    }
}

#[test]
fn no_repair_runs_git_in_a_submodule_that_mxv_does_not_read_or_in_a_repository_inside_it() {
    let held = ["lib", "lib/inner", "library"].map(|path| {
        let mut one = held(HeldBy::Repository, path, vec![on("refs/heads/fix")]);
        one.remote = one.remote.filter(|_| path != "lib/inner");
        one
    });
    let failure = MxvFailure::Unpushed {
        name: "fix".to_owned(),
        path: "/w/app".into(),
        work: Box::new(Unpushed {
            commits: 3,
            held: held.into(),
            unread: vec![
                Unread::SubmoduleElsewhere("lib".to_owned()),
                Unread::Repository("lib/other".to_owned()),
            ],
            ..Unpushed::default()
        }),
        flags: flags(true, false, false),
        archives: None,
    };
    let steps = format!("{:?} {:?}", failure.recovery(), failure.alternatives());
    assert!(
        steps.contains("git -C /w/app/library push origin fix"),
        "{steps}"
    );
    assert!(!steps.contains("git -C /w/app/lib "), "{steps}");
    assert!(!steps.contains("lib/inner"), "{steps}");
    assert!(!steps.contains("lib/other"), "{steps}");
}

#[test]
fn a_refusal_for_changes_moves_out_a_submodule_that_mxv_does_not_read_before_any_git_command() {
    let step = |uncounted_submodule| {
        repair(&MxvFailure::Dirty {
            name: "fix".to_owned(),
            changes: vec!["app: notes.md".to_owned()],
            uncounted_submodule,
            flags: flags(false, false, false),
            archives: None,
        })
    };
    assert!(step(false).contains("git status --ignore-submodules=none"));
    let first = step(true);
    assert!(first.starts_with("move each submodule"), "{first}");
    assert!(first.contains("run no git command"), "{first}");
    assert!(!first.contains("git status"), "{first}");
}
