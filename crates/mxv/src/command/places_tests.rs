//! A table test for each place that prints a command line with a file
//! name, branch, origin or directory in it. Each reads every printed line
//! back through sh, bash, zsh and fish with each of [`VALUES`], and checks
//! that a value with a line feed leaves the command out.

use std::path::{Path, PathBuf};

use crumbkit::{Failure as _, Recovery, Then};
use multiverse::{BoardMount, Operation, RenamedVolume, RepoUrlError};

use super::testing::{
    UNPRINTABLE, VALUES, advice, check_read_back, given, leaves_out, lines, program_line, run_line,
    words,
};
use crate::archive::failure::ArchiveFailure;
use crate::archive::failure::remedy;
use crate::failures::add::{Given, Resume};
use crate::failures::origin::repository_origin_recovery;
use crate::failures::{MxvFailure, RemoveFlags, Unpushed};
use crate::needed::failures::{NeededFolder, SharedFolder, Unreachable};
use crate::needs::{origin_missing, origin_not_hosted};
use crate::run::SharedTask;
use crate::run_failures::hints::{volume_copy, volumes_renamed};
use crate::run_failures::tests::call;

#[test]
fn a_file_whose_mark_stops_an_archive_is_one_word_of_the_git_command() {
    for value in VALUES.into_iter().chain(UNPRINTABLE) {
        let dir = format!("/w/{value}");
        let text = remedy::hidden(Path::new(&dir), value, "--no-skip-worktree");
        if UNPRINTABLE.contains(&value) {
            assert!(leaves_out(&text, "git", value), "{text}");
            continue;
        }
        check_read_back(
            &text,
            &[words(&[
                "git",
                "-C",
                &dir,
                "update-index",
                "--no-skip-worktree",
                "--",
                value,
            ])],
        );
    }
}

#[test]
fn a_submodule_with_a_paused_merge_is_one_word_of_each_git_command() {
    for value in VALUES.into_iter().chain(UNPRINTABLE) {
        let text = remedy::paused(Path::new("/w/app"), value, Operation::Merge);
        if UNPRINTABLE.contains(&value) {
            assert!(leaves_out(&text, "git", value), "{text}");
            continue;
        }
        let dir = if value.is_empty() {
            "/w/app".to_owned()
        } else {
            format!("/w/app/{value}")
        };
        check_read_back(
            &text,
            &[
                words(&["git", "-C", &dir, "commit"]),
                words(&["git", "-C", &dir, "merge", "--abort"]),
            ],
        );
    }
}

/// Returns the refusal of a restore of `triage` whose branch `branch` of
/// `/r/app` moved.
fn moved(branch: &str) -> ArchiveFailure {
    ArchiveFailure::BranchMoved {
        name: "triage".to_owned(),
        folder: "app".to_owned(),
        branch: branch.to_owned(),
        pinned: "0123abc".to_owned(),
        tip: "4567def".to_owned(),
        repository: "/r/app".into(),
        given: crate::archive::failure::Given::default(),
    }
}

/// Checks that the step of `moved(branch)` reads the branch back as one word.
fn check_moved(branch: &str) {
    let failure = moved(branch);
    check_read_back(
        &advice(&failure.recovery()),
        &[words(&["git", "-C", "/r/app", "branch", "-m", branch])],
    );
}

#[test]
fn a_branch_that_moved_before_a_restore_is_one_word_of_the_git_command() {
    for value in VALUES {
        check_moved(value);
    }
    for value in UNPRINTABLE {
        let text = advice(&moved(value).recovery());
        assert!(leaves_out(&text, "git", value), "{text}");
    }
}

/// Returns what a caller of `mxv add --needed -w triage` gave.
fn needed() -> Given {
    given(&["--needed"])
}

/// Returns the failure of a provider whose origin key is `origin`.
fn unreachable(origin: &str) -> Unreachable {
    Unreachable {
        origin: origin.to_owned(),
        consumer: "app".to_owned(),
        need: "auth".to_owned(),
        reason: String::new(),
        address_unknown: false,
        given: needed(),
    }
}

#[test]
fn a_provider_that_cannot_be_fetched_is_one_word_of_git_ls_remote() {
    for value in VALUES.into_iter().chain(PUNCTUATED) {
        let failure = unreachable(value);
        check_read_back(
            &program_line(&failure.recovery(), "git"),
            &[words(&["git", "ls-remote", &format!("https://{value}")])],
        );
        let [again] = failure.alternatives().try_into().unwrap();
        assert_eq!(run_line(&again), "`mxv add --workspace triage --needed`");
    }
    for value in UNPRINTABLE {
        let failure = unreachable(value);
        let text = advice(&failure.recovery());
        assert!(leaves_out(&text, "git", value), "{text}");
        assert_eq!(
            run_line(&failure.recovery()),
            "`mxv add --workspace triage --needed`"
        );
        assert!(failure.alternatives().is_empty(), "{failure:?}");
    }
}

#[test]
fn two_providers_of_one_folder_name_the_second_as_one_word_of_mxv_add() {
    // crumbkit leaves a call with one of `UNPRINTABLE` out of the text.
    for value in VALUES.into_iter().chain(PUNCTUATED) {
        let shared = SharedFolder {
            folder: "app".to_owned(),
            first: "github.com/acme/app".to_owned(),
            second: value.to_owned(),
            repo: Some(value.to_owned()),
            given: needed(),
        };
        let line = run_line(&shared.recovery());
        // A value that starts with `-` follows its flag after an `=`.
        let expected = if value.starts_with('-') {
            words(&[
                "mxv",
                "add",
                "--workspace",
                "triage",
                &format!("--repo={value}"),
                "--as",
            ])
        } else {
            words(&[
                "mxv",
                "add",
                "--workspace",
                "triage",
                "--repo",
                value,
                "--as",
            ])
        };
        assert!(line.ends_with(" --as <FOLDER>`"), "{line}");
        check_read_back(&line, &[expected]);
    }
}

/// Returns what resumes a checkout of the person's repository `repo`.
fn resumed(repo: PathBuf) -> Box<Resume> {
    Box::new(Resume {
        repo: Some(repo),
        ..Resume::default()
    })
}

#[test]
fn an_unfinished_checkout_is_one_word_of_mxv_add() {
    // crumbkit leaves a call with one of `UNPRINTABLE` out of the text.
    for value in VALUES.into_iter().chain(PUNCTUATED) {
        let repository = format!("/r/{value}");
        let failure = MxvFailure::Incomplete {
            name: "triage".to_owned(),
            folder: "app".to_owned(),
            repository: PathBuf::from(&repository),
            resume: resumed(PathBuf::from(&repository)),
        };
        check_read_back(
            &run_line(&failure.recovery()),
            &[words(&[
                "mxv",
                "add",
                "--workspace",
                "triage",
                "--repo",
                &repository,
                "--as",
                "app",
            ])],
        );
    }
}

#[test]
fn an_add_that_needs_a_manifest_runs_again_with_what_the_caller_gave_and_a_manifest() {
    for (gave, runs) in [
        (
            &["--repo", "web"][..],
            "`mxv add --workspace triage --repo web --manifest <FILE>`",
        ),
        (
            &["--repo", "web", "--as", "site", "--no-clone", "--dry-run"],
            "`mxv add --workspace triage --repo web --as site --manifest <FILE> --no-clone --dry-run`",
        ),
        (
            &["--needed"],
            "`mxv add --workspace triage --needed --manifest <FILE>`",
        ),
    ] {
        let refused = given(gave).needs_manifest("/w/triage/mxv.toml".into(), "api".to_owned());
        assert_eq!(run_line(&refused.recovery()), runs, "{gave:?}");
    }
}

#[test]
fn the_steps_of_add_needed_keep_every_flag_that_the_caller_gave() {
    let gave = &[
        "--needed",
        "--manifest",
        "next.toml",
        "--no-clone",
        "--dry-run",
    ];
    let shared = SharedFolder {
        folder: "auth".to_owned(),
        first: "github.com/acme/auth".to_owned(),
        second: "github.com/other/auth".to_owned(),
        repo: Some("github.com/other/auth".to_owned()),
        given: given(gave),
    };
    assert_eq!(
        run_line(&shared.recovery()),
        "`mxv add --workspace triage --repo github.com/other/auth --as <FOLDER> --manifest next.toml --no-clone --dry-run`"
    );
    let (repository, folder) = ("github.com/acme/auth".to_owned(), "auth".to_owned());
    for taken in [
        NeededFolder::Checkout {
            repository: repository.clone(),
            repo: Some(repository.clone()),
            folder: folder.clone(),
            given: given(gave),
        },
        NeededFolder::Path {
            repository: repository.clone(),
            repo: Some(repository.clone()),
            folder: folder.clone(),
            given: given(gave),
        },
        NeededFolder::Invalid {
            repo: Some(repository.clone()),
            repository,
            folder,
            reason: String::new(),
            given: given(gave),
        },
    ] {
        assert_eq!(
            run_line(&taken.recovery()),
            "`mxv add --workspace triage --repo github.com/acme/auth --as <FOLDER> --manifest next.toml --no-clone --dry-run`"
        );
    }
    let unreachable = Unreachable {
        given: given(gave),
        ..unreachable("github.com/acme/auth")
    };
    let [again] = unreachable.alternatives().try_into().unwrap();
    assert_eq!(
        run_line(&again),
        "`mxv add --workspace triage --needed --manifest next.toml --no-clone --dry-run`"
    );
    // A dry run records no address, so this step is none.
    let address_unknown = Unreachable {
        address_unknown: true,
        ..unreachable
    };
    assert_eq!(
        run_line(&address_unknown.recovery()),
        "`mxv add --workspace triage --repo <PATH|ORIGIN> --manifest next.toml --no-clone`"
    );
    assert!(address_unknown.alternatives().is_empty());
}

#[test]
fn a_path_that_is_not_utf8_leaves_the_placeholder_of_its_argument() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt as _;

    let failure = MxvFailure::Incomplete {
        name: "triage".to_owned(),
        folder: "app".to_owned(),
        repository: PathBuf::from(OsStr::from_bytes(b"/r/\xff")),
        resume: resumed(PathBuf::from(OsStr::from_bytes(b"/r/\xff"))),
    };
    assert_eq!(
        run_line(&failure.recovery()),
        "`mxv add --workspace triage --repo <PATH|ORIGIN> --as app`"
    );
}

/// Returns the refusals of a removal of a checkout at `path` of the
/// repository `repository`, with the git commands that each prints.
fn removal_refusals(repository: &str, path: &str) -> Vec<(MxvFailure, Vec<Vec<String>>)> {
    let (name, flags) = ("triage".to_owned(), RemoveFlags::default());
    let at = PathBuf::from(path);
    vec![
        (
            MxvFailure::Locked {
                name: name.clone(),
                repository: PathBuf::from(repository),
                path: at.clone(),
                gone: false,
                reason: String::new(),
            },
            vec![words(&[
                "git", "-C", repository, "worktree", "unlock", path,
            ])],
        ),
        (
            MxvFailure::StrayCommits {
                name: name.clone(),
                path: at.clone(),
                gone: false,
                commits: 1,
                flags,
            },
            vec![words(&["git", "-C", path, "switch", "-c"])],
        ),
        (
            MxvFailure::Unpushed {
                name: name.clone(),
                path: at.clone(),
                work: Box::new(Unpushed {
                    commits: 1,
                    ..Unpushed::default()
                }),
                flags,
                archives: None,
            },
            vec![words(&["git", "-C", path, "push", "origin", "HEAD"])],
        ),
        (
            MxvFailure::Stashed {
                name,
                path: at,
                stashes: 1,
                flags,
                archives: None,
            },
            vec![words(&["git", "-C", path, "stash", "pop", "--index"])],
        ),
    ]
}

#[test]
fn a_refused_removal_names_its_checkout_as_one_word_of_each_git_command() {
    for value in VALUES.into_iter().chain(UNPRINTABLE) {
        let (repository, path) = (format!("/r/{value}"), format!("/w/{value}"));
        for (failure, expected) in removal_refusals(&repository, &path) {
            let text = advice(&failure.recovery());
            if UNPRINTABLE.contains(&value) {
                assert!(leaves_out(&text, "git", value), "{text}");
                continue;
            }
            check_read_back(&text, &expected);
        }
    }
}

#[test]
fn a_refused_origin_names_its_repository_as_one_word_of_git_remote_set_url() {
    for value in VALUES.into_iter().chain(UNPRINTABLE) {
        let repository = format!("/r/{value}");
        let text = advice(&repository_origin_recovery(
            &PathBuf::from(&repository),
            RepoUrlError::Query,
        ));
        if UNPRINTABLE.contains(&value) {
            assert!(leaves_out(&text, "git", value), "{text}");
            continue;
        }
        check_read_back(
            &text,
            &[words(&[
                "git",
                "-C",
                &repository,
                "remote",
                "set-url",
                "origin",
            ])],
        );
    }
}

/// The example URL that the hints of a checkout without a hosted origin
/// put after the command, which holds placeholders and so is no word to
/// read back.
const EXAMPLE_URL: &str = " https://github.com/<owner>/<repository>`";

#[test]
fn a_checkout_without_an_origin_is_one_word_of_git_remote_add() {
    for value in VALUES.into_iter().chain(UNPRINTABLE) {
        let dir = format!("/w/{value}");
        let text = advice(&origin_missing(&dir));
        if UNPRINTABLE.contains(&value) {
            assert!(leaves_out(&text, "git", value), "{text}");
            continue;
        }
        assert!(text.contains(EXAMPLE_URL), "{text}");
        check_read_back(
            &text.replace(EXAMPLE_URL, "`"),
            &[words(&["git", "-C", &dir, "remote", "add", "origin"])],
        );
    }
}

#[test]
fn a_checkout_whose_origin_names_no_hosted_repository_is_one_word_of_git_remote_set_url() {
    for value in VALUES.into_iter().chain(UNPRINTABLE) {
        let dir = format!("/w/{value}");
        let text = advice(&origin_not_hosted(&dir, None));
        if UNPRINTABLE.contains(&value) {
            assert!(leaves_out(&text, "git", value), "{text}");
            continue;
        }
        assert!(text.contains(EXAMPLE_URL), "{text}");
        check_read_back(
            &text.replace(EXAMPLE_URL, "`"),
            &[words(&["git", "-C", &dir, "remote", "set-url", "origin"])],
        );
    }
}

#[test]
fn an_ambiguous_task_keeps_its_name_and_its_words_in_each_checkouts_run() {
    // crumbkit leaves a call with one of `UNPRINTABLE` out of the text.
    for value in VALUES {
        let failure = SharedTask {
            workspace: "triage".to_owned(),
            task: value.to_owned(),
            call: Box::new(call(&[value, "--dry-run", value])),
            checkouts: vec!["app".to_owned(), "api".to_owned()],
        };
        let mut steps = vec![failure.recovery()];
        steps.extend(failure.alternatives());
        assert_eq!(steps.len(), 2, "{steps:?}");
        for (step, checkout) in steps.iter().zip(["app", "api"]) {
            check_read_back(
                &run_line(step),
                &[words(&[
                    "mxv",
                    "run",
                    "--workspace",
                    "triage",
                    "--repo",
                    checkout,
                    value,
                    "--dry-run",
                    value,
                ])],
            );
        }
    }
}

#[test]
fn a_board_mount_that_failed_to_update_is_one_word_of_board_mount_update() {
    for value in VALUES.into_iter().chain(UNPRINTABLE) {
        let board = format!("/b/{value}");
        let text = crate::sweep::retry(&BoardMount::new(PathBuf::from(&board), value.to_owned()));
        if UNPRINTABLE.contains(&value) {
            assert!(leaves_out(&text, "board", value), "{text}");
            continue;
        }
        check_read_back(
            &text,
            &[words(&["board", "-C", &board, "mount", "update", value])],
        );
    }
}

/// Returns the docker volume `old` that becomes `new` with `labels`.
fn renamed(old: &str, new: &str, label: &str) -> RenamedVolume {
    RenamedVolume::new(
        "data".to_owned(),
        old.to_owned(),
        new.to_owned(),
        vec![label.to_owned()],
    )
}

#[test]
fn a_renamed_volume_with_a_label_is_one_word_of_each_docker_command() {
    let caller = given(&["--repo", "app"]);
    for value in VALUES.into_iter().chain(UNPRINTABLE) {
        let data = renamed("triage_data", "triage_app_data", value);
        let cache = renamed("triage_cache", "triage_app_cache", value);
        let steps = volumes_renamed(&[data], &caller);
        let text = advice(&steps.recovery);
        let [person] = &steps.alternatives[..] else {
            panic!("{steps:?}");
        };
        check_read_back(
            &advice(person),
            &[words(&["docker", "volume", "rm", "triage_data"])],
        );
        assert!(
            matches!(
                person,
                Recovery::After {
                    then: Then::Terminal(_),
                    ..
                }
            ),
            "{person:?}"
        );
        if UNPRINTABLE.contains(&value) {
            assert!(leaves_out(&text, "docker", value), "{text}");
            // The words are there once, however many volumes need them.
            let both = volumes_renamed(
                &[renamed("triage_data", "triage_app_data", value), cache],
                &caller,
            );
            assert_eq!(advice(&both.recovery), text);
            continue;
        }
        check_read_back(
            &text,
            &[
                words(&[
                    "docker",
                    "volume",
                    "create",
                    "--label",
                    value,
                    "--",
                    "triage_app_data",
                ]),
                words(&[
                    "docker",
                    "run",
                    "--rm",
                    "-v",
                    "triage_data:/from",
                    "-v",
                    "triage_app_data:/to",
                    "busybox:1.37.0",
                    "cp",
                    "-a",
                    "/from/.",
                    "/to/",
                ]),
            ],
        );
    }
}

/// Values with a semicolon, a quote or a `#`, which each printed command
/// line holds as one word.
const PUNCTUATED: [&str; 2] = ["a;echo two", "a\\';echo two;#"];

#[test]
fn a_punctuated_value_is_one_word_of_each_command_line_that_mxv_prints() {
    for value in PUNCTUATED {
        let dir = format!("/w/{value}");
        check_read_back(
            &remedy::hidden(Path::new(&dir), value, "--no-skip-worktree"),
            &[words(&[
                "git",
                "-C",
                &dir,
                "update-index",
                "--no-skip-worktree",
                "--",
                value,
            ])],
        );
        let at = format!("/w/app/{value}");
        check_read_back(
            &remedy::paused(Path::new("/w/app"), value, Operation::Merge),
            &[
                words(&["git", "-C", &at, "commit"]),
                words(&["git", "-C", &at, "merge", "--abort"]),
            ],
        );
        check_moved(value);
        let repository = format!("/r/{value}");
        for (failure, expected) in removal_refusals(&repository, &dir) {
            check_read_back(&advice(&failure.recovery()), &expected);
        }
        check_read_back(
            &advice(&repository_origin_recovery(
                &PathBuf::from(&repository),
                RepoUrlError::Query,
            )),
            &[words(&[
                "git",
                "-C",
                &repository,
                "remote",
                "set-url",
                "origin",
            ])],
        );
        let ambiguous = SharedTask {
            workspace: "triage".to_owned(),
            task: value.to_owned(),
            call: Box::new(call(&[value])),
            checkouts: vec!["app".to_owned()],
        };
        check_read_back(
            &run_line(&ambiguous.recovery()),
            &[words(&[
                "mxv",
                "run",
                "--workspace",
                "triage",
                "--repo",
                "app",
                value,
            ])],
        );
        let board = format!("/b/{value}");
        check_read_back(
            &crate::sweep::retry(&BoardMount::new(PathBuf::from(&board), value.to_owned())),
            &[words(&["board", "-C", &board, "mount", "update", value])],
        );
        let docker = volume_copy(&renamed("triage_data", "triage_app_data", value))
            .expect("a punctuated label prints its commands");
        let create = words(&[
            "docker",
            "volume",
            "create",
            "--label",
            value,
            "--",
            "triage_app_data",
        ]);
        let found = lines(&docker, "docker");
        crumbkit_test::check_shell_words(&[(
            found[0],
            &create.iter().map(String::as_str).collect::<Vec<_>>(),
        )]);
    }
}

#[test]
fn a_submodule_path_with_a_backtick_prints_the_backtick_as_an_escape() {
    let value = "x` echo two;echo '";
    let text = remedy::paused(Path::new("/w/app"), value, Operation::Merge);
    assert_eq!(
        text,
        "Finish it in \"/w/app/x\\u{60} echo two;echo '\". Only a person decides to abort it, which drops the conflict resolutions and every other change made since it paused."
    );
}
