#![expect(clippy::disallowed_methods, reason = "the tests read the real clock")]

use std::fs;

use crate::address::{Address, ChosenBy};
use crate::backend::{Backend as _, Changes, ListsCheckouts as _};
use crate::error::Error;
use crate::git::ssh::with_env;
use crate::git::stderr::message;
use crate::git::{Git, explanation};
use crate::testing::{SSH_ORIGIN, advance_origin, by_person, fake_ssh, fixture, git, write};

#[test]
fn a_status_longer_than_the_kept_output_of_a_command_names_every_path() {
    let fixture = fixture();
    let padding = "x".repeat(100);
    for index in 0..12_000 {
        write(
            fixture.clone.join(format!("{padding}-{index:05}.txt")),
            "work\n",
        );
    }
    let changes = Git.changes(&fixture.clone).unwrap();
    assert_eq!(changes.changed.len(), 12_000);
}

#[test]
fn a_worktree_has_no_submodule_git_directories_to_read() {
    let fixture = fixture();
    let dir = tempfile::tempdir().unwrap();
    let worktree = dir.path().join("worktree");
    let path = worktree.to_string_lossy().into_owned();
    git(
        &fixture.clone,
        &["worktree", "add", "--quiet", "-b", "side", &path],
    );
    assert_eq!(
        Git.unpushed_commits(&worktree, &crate::Host::mxv())
            .unwrap(),
        Vec::<String>::new()
    );
}

#[test]
fn the_git_directory_of_a_clone_is_not_a_repository() {
    let fixture = fixture();
    let error = Git.repository(&fixture.clone.join(".git")).unwrap_err();
    assert!(
        matches!(error, Error::RepositoryNotFound { .. }),
        "{error:?}"
    );
}

#[test]
fn a_tracked_directory_with_a_junk_head_and_objects_resolves_to_the_enclosing_clone() {
    let fixture = fixture();
    let tracked = fixture.clone.join("tracked");
    fs::create_dir_all(tracked.join("objects")).unwrap();
    write(tracked.join("HEAD"), "junk\n");
    write(tracked.join("objects").join("file"), "junk\n");
    git(&fixture.clone, &["add", "tracked"]);
    git(&fixture.clone, &["commit", "--quiet", "-m", "Tracked"]);
    let repository = Git.repository(&tracked).unwrap();
    assert_eq!(
        repository.root.canonicalize().unwrap(),
        fixture.clone.canonicalize().unwrap()
    );
}

#[test]
fn a_directory_without_a_git_entry_that_imitates_a_git_directory_is_not_read_as_a_checkout() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().canonicalize().unwrap().join("lost-its-git");
    fs::create_dir_all(dir.join("objects")).unwrap();
    fs::create_dir_all(dir.join("refs")).unwrap();
    write(dir.join("HEAD"), "ref: refs/heads/main\n");
    write(dir.join("objects").join("x"), "tracked\n");
    write(dir.join("refs").join("x"), "tracked\n");
    write(
        dir.join("config"),
        "[core]\n\trepositoryformatversion = 0\n",
    );
    let head = Git.head(&dir).unwrap();
    assert_ne!(head.toplevel, Some(dir));
}

#[test]
fn a_directory_of_files_with_the_layout_of_a_git_directory_is_not_a_repository() {
    let fixture = fixture();
    let folder = fixture.clone.join("folder");
    let origin = fixture.dir.path().join("origin.git");
    let words = ["clone", "--quiet", "--bare", origin.to_str().unwrap()];
    git(&fixture.clone, &[&words[..], &["folder"]].concat());
    git(&folder, &["config", "core.bare", "false"]);
    git(&folder, &["config", "core.worktree", "."]);
    for path in [folder.clone(), folder.join("refs")] {
        let error = Git.repository(&path).unwrap_err();
        assert!(
            matches!(error, Error::RepositoryNotFound { .. }),
            "{error:?}"
        );
    }
    let holder = Git.repository(&fixture.clone).unwrap();
    assert_eq!(holder.root, fixture.clone.canonicalize().unwrap());
}

#[test]
fn a_top_level_without_a_git_entry_is_not_a_repository_for_any_version_of_git() {
    let fixture = fixture();
    let folder = fixture.clone.join("folder");
    git(&fixture.clone, &["init", "--quiet", "--bare", "folder"]);
    git(&folder, &["config", "core.bare", "false"]);
    git(&folder, &["config", "core.worktree", "."]);
    // git finds the folder itself, as a git that does not know
    // `safe.bareRepository` does.
    let (head, repository) = (Git.head(&folder), Git.repository(&folder));
    let toplevel = head.unwrap().toplevel.unwrap();
    assert_eq!(toplevel, folder.canonicalize().unwrap());
    let error = repository.unwrap_err();
    assert!(
        matches!(error, Error::RepositoryNotFound { .. }),
        "{error:?}"
    );
}

#[test]
fn a_directory_outside_any_repository_is_not_a_repository() {
    let dir = tempfile::tempdir().unwrap();
    let error = Git.repository(dir.path()).unwrap_err();
    assert!(
        matches!(error, Error::RepositoryNotFound { .. }),
        "{error:?}"
    );
}

#[test]
fn a_path_that_does_not_exist_is_not_a_repository() {
    let dir = tempfile::tempdir().unwrap();
    let error = Git.repository(&dir.path().join("missing")).unwrap_err();
    assert!(
        matches!(error, Error::RepositoryNotFound { .. }),
        "{error:?}"
    );
}

#[test]
fn a_repository_without_an_origin_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    git(dir.path(), &["init", "--quiet"]);
    let error = Git.repository(dir.path()).unwrap_err();
    assert!(matches!(error, Error::NoOrigin { .. }), "{error:?}");
}

#[test]
fn a_subdirectory_of_a_clone_names_the_clone_and_its_directory_name() {
    let fixture = fixture();
    let sub = fixture.clone.join("sub");
    fs::create_dir(&sub).unwrap();
    let repository = Git.repository(&sub).unwrap();
    assert_eq!(repository.root, fixture.clone);
    assert_eq!(repository.name, "app");
}

#[test]
fn the_base_is_the_default_branch_of_origin() {
    let fixture = fixture();
    assert_eq!(
        Git.base(&fixture.clone).unwrap(),
        "refs/remotes/origin/main"
    );
}

#[test]
fn a_checkout_starts_at_the_fetched_base_on_a_branch_that_tracks_nothing() {
    let fixture = fixture();
    let latest = advance_origin(&fixture);
    Git.fetch(&fixture.clone).unwrap();
    let checkout = fixture.dir.path().join("work");
    let created = Git
        .create_branch(&fixture.clone, "reading-list", "refs/remotes/origin/main")
        .unwrap();
    assert_eq!(created.as_deref(), Some(latest.as_str()));
    let commit = Git
        .add_checkout(&fixture.clone, &checkout, "reading-list")
        .unwrap();
    assert_eq!(commit, latest);
    let listed = Git.listed_checkout(&fixture.clone, &checkout).unwrap();
    assert_eq!(listed.and_then(|listed| listed.head), Some(latest));
    let upstream = git(
        &checkout,
        &[
            "for-each-ref",
            "--format=%(upstream)",
            "refs/heads/reading-list",
        ],
    );
    assert_eq!(upstream.trim(), "");
}

#[test]
fn the_head_names_the_current_branch_and_commit_and_no_branch_when_detached() {
    let fixture = fixture();
    let commit = git(&fixture.clone, &["rev-parse", "HEAD"])
        .trim()
        .to_owned();
    let head = Git.head(&fixture.clone).unwrap();
    assert_eq!(head.branch.as_deref(), Some("main"));
    assert_eq!(head.commit.as_deref(), Some(commit.as_str()));
    git(&fixture.clone, &["switch", "--quiet", "--detach"]);
    let head = Git.head(&fixture.clone).unwrap();
    assert_eq!(head.branch, None);
    assert_eq!(head.commit.as_deref(), Some(commit.as_str()));
}

#[test]
fn a_new_file_in_a_checkout_is_a_change() {
    let fixture = fixture();
    assert_eq!(Git.changes(&fixture.clone).unwrap(), Changes::default());
    write(fixture.clone.join("notes.md"), "notes");
    assert_eq!(
        Git.changes(&fixture.clone).unwrap().changed,
        ["?? notes.md"]
    );
}

#[test]
fn an_ignored_file_and_an_ignored_directory_are_listed_apart_from_the_changes() {
    let fixture = fixture();
    write(fixture.clone.join(".git/info/exclude"), ".env\ntarget/\n");
    write(fixture.clone.join(".env"), "TOKEN=x");
    fs::create_dir_all(fixture.clone.join("target/debug")).unwrap();
    write(fixture.clone.join("target/debug/mxv"), "binary");
    let changes = Git.changes(&fixture.clone).unwrap();
    assert!(changes.changed.is_empty(), "{changes:?}");
    assert_eq!(changes.ignored, [".env", "target/"]);
}

#[test]
fn a_path_with_a_space_or_a_non_ascii_character_is_listed_as_it_is_named() {
    let fixture = fixture();
    write(
        fixture.clone.join(".git/info/exclude"),
        "build output/\n*.log\n",
    );
    fs::create_dir_all(fixture.clone.join("build output")).unwrap();
    write(fixture.clone.join("build output/app"), "binary");
    write(fixture.clone.join("caf\u{e9}.log"), "log");
    write(fixture.clone.join("my notes.md"), "notes");
    let changes = Git.changes(&fixture.clone).unwrap();
    assert_eq!(changes.ignored, ["build output/", "caf\u{e9}.log"]);
    assert_eq!(changes.changed, ["?? my notes.md"]);
}

#[test]
fn a_renamed_file_is_one_change() {
    let fixture = fixture();
    write(fixture.clone.join("README.md"), "readme");
    git(&fixture.clone, &["add", "README.md"]);
    git(&fixture.clone, &["commit", "--quiet", "-m", "Add a readme"]);
    git(&fixture.clone, &["mv", "README.md", "READ ME.md"]);
    let changes = Git.changes(&fixture.clone).unwrap();
    assert_eq!(changes.changed, ["R  READ ME.md"]);
}

#[test]
fn a_branch_counts_the_commits_that_its_base_does_not_hold() {
    let fixture = fixture();
    let base = "refs/remotes/origin/main";
    let checkout = fixture.dir.path().join("work");
    work(&fixture, &checkout, "topic");
    let unmerged = || {
        Git.unmerged_commits(&fixture.clone, "refs/heads/topic", base)
            .unwrap()
    };
    assert_eq!(unmerged(), Some(0));
    for _ in 0..2 {
        git(
            &checkout,
            &["commit", "--quiet", "--allow-empty", "-m", "Work"],
        );
    }
    assert_eq!(unmerged(), Some(2));
    git(&fixture.clone, &["update-ref", "-d", base]);
    assert_eq!(unmerged(), None);
}

/// Creates the branch `branch` from `origin/main` and checks it out at
/// `checkout`.
fn work(fixture: &crate::testing::Fixture, checkout: &std::path::Path, branch: &str) {
    Git.create_branch(&fixture.clone, branch, "refs/remotes/origin/main")
        .unwrap();
    Git.add_checkout(&fixture.clone, checkout, branch).unwrap();
}

#[test]
fn creating_a_branch_that_exists_leaves_it_where_it_was() {
    let fixture = fixture();
    git(
        &fixture.clone,
        &["commit", "--quiet", "--allow-empty", "-m", "Mine"],
    );
    let mine = git(&fixture.clone, &["rev-parse", "HEAD"]);
    git(&fixture.clone, &["branch", "topic"]);
    let created = Git
        .create_branch(&fixture.clone, "topic", "refs/remotes/origin/main")
        .unwrap();
    assert_eq!(created, None);
    assert_eq!(git(&fixture.clone, &["rev-parse", "topic"]), mine);
}

#[test]
fn a_branch_is_deleted_at_a_commit_only_while_it_still_points_there() {
    let fixture = fixture();
    let start = Git
        .create_branch(&fixture.clone, "topic", "refs/remotes/origin/main")
        .unwrap()
        .unwrap();
    git(
        &fixture.clone,
        &["commit", "--quiet", "--allow-empty", "-m", "Moved"],
    );
    git(&fixture.clone, &["branch", "--force", "topic", "HEAD"]);
    assert!(
        Git.delete_branch_at(&fixture.clone, "topic", &start)
            .is_err()
    );
    let moved = git(&fixture.clone, &["rev-parse", "HEAD"]);
    assert_eq!(
        Git.branch_tip(&fixture.clone, "topic").unwrap(),
        Some(moved.trim().to_owned())
    );
}

#[test]
fn a_branch_that_does_not_exist_has_no_tip() {
    let fixture = fixture();
    assert_eq!(
        Git.branch_tip(&fixture.clone, "no-such-branch").unwrap(),
        None
    );
}

#[test]
fn a_listed_checkout_reports_its_lock_and_a_detached_head() {
    let fixture = fixture();
    let checkout = fixture.dir.path().join("work");
    work(&fixture, &checkout, "topic");
    let path = checkout.to_str().unwrap();
    git(
        &fixture.clone,
        &["worktree", "lock", "--reason", "initializing", path],
    );
    git(&checkout, &["switch", "--quiet", "--detach"]);
    let listed = Git
        .listed_checkout(&fixture.clone, &checkout)
        .unwrap()
        .unwrap();
    assert_eq!(listed.locked.as_deref(), Some(crate::backend::INITIALIZING));
    assert!(listed.detached);
    Git.unlock_checkout(&fixture.clone, &checkout).unwrap();
    let listed = Git
        .listed_checkout(&fixture.clone, &checkout)
        .unwrap()
        .unwrap();
    assert_eq!(listed.locked, None);
}

#[test]
fn commits_on_a_detached_head_count_as_stray_and_commits_on_any_branch_do_not() {
    let fixture = fixture();
    let checkout = fixture.dir.path().join("work");
    work(&fixture, &checkout, "topic");
    git(
        &checkout,
        &["commit", "--quiet", "--allow-empty", "-m", "Work"],
    );
    assert_eq!(Git.stray_commits(&checkout, "HEAD").unwrap(), 0);
    git(&checkout, &["switch", "--quiet", "--detach"]);
    git(
        &checkout,
        &["commit", "--quiet", "--allow-empty", "-m", "Lost"],
    );
    assert_eq!(Git.stray_commits(&checkout, "HEAD").unwrap(), 1);
    let head = git(&checkout, &["rev-parse", "HEAD"]);
    assert_eq!(Git.stray_commits(&fixture.clone, head.trim()).unwrap(), 1);
}

#[test]
fn a_failure_message_prefers_the_last_fatal_or_error_line() {
    let stderr = "hint: try this\nerror: first\nwarning: noise\nfatal: the cause\nhint: more\n";
    assert_eq!(message(stderr), "fatal: the cause");
}

#[cfg(unix)]
#[test]
fn a_failure_of_a_command_that_a_signal_ended_names_the_signal() {
    use std::os::unix::process::ExitStatusExt as _;
    use std::process::ExitStatus;
    let killed = ExitStatus::from_raw(9);
    assert_eq!(explanation(killed, ""), "git was ended by signal 9");
    assert_eq!(
        explanation(killed, "fatal: the cause\n"),
        "\"fatal: the cause\" (git was ended by signal 9)"
    );
    assert_eq!(
        explanation(ExitStatus::from_raw(1 << 8), "fatal: the cause\n"),
        "\"fatal: the cause\""
    );
}

#[test]
fn a_failure_message_without_a_fatal_line_quotes_the_last_lines_that_are_not_hints() {
    let stderr = "one\ntwo\nhint: skip\nthree\nfour\nfive\nsix\n\n";
    assert_eq!(message(stderr), "two / three / four / five / six");
}

#[test]
fn a_symbolic_link_in_place_of_a_checkout_is_not_the_checkout() {
    let fixture = fixture();
    let checkout = fixture.dir.path().join("work");
    work(&fixture, &checkout, "topic");
    let moved = fixture.dir.path().join("moved");
    git(
        &fixture.clone,
        &[
            "worktree",
            "move",
            checkout.to_str().unwrap(),
            moved.to_str().unwrap(),
        ],
    );
    std::os::unix::fs::symlink(&moved, &checkout).unwrap();
    assert_eq!(
        Git.listed_checkout(&fixture.clone, &checkout).unwrap(),
        None
    );
    assert!(
        Git.listed_checkout(&fixture.clone, &moved)
            .unwrap()
            .is_some()
    );
}

#[test]
fn a_failed_command_names_its_operation_and_the_last_line_of_its_error() {
    let fixture = fixture();
    let error = Git
        .delete_branch_at(
            &fixture.clone,
            "no-such-branch",
            "0123456789012345678901234567890123456789",
        )
        .unwrap_err();
    let Error::CommandFailed {
        operation, message, ..
    } = error
    else {
        panic!("{error:?}");
    };
    assert_eq!(operation, "update-ref -d");
    assert!(message.contains("no-such-branch"), "{message}");
}

#[test]
fn a_fetch_from_a_local_origin_that_is_gone_still_fails_as_a_plain_git_failure() {
    let fixture = fixture();
    fs::remove_dir_all(&fixture.origin).unwrap();
    let error = Git.fetch(&fixture.clone).unwrap_err();
    assert!(
        matches!(
            error,
            Error::CommandFailed {
                operation: "fetch origin",
                ..
            }
        ),
        "{error:?}"
    );
}

#[test]
fn the_fetch_of_origin_contacts_no_submodule_origin() {
    let fixture = fixture();
    let root = fixture.dir.path().canonicalize().unwrap();
    let lib = root.join("lib");
    fs::create_dir(&lib).unwrap();
    git(&lib, &["init", "--quiet", "--initial-branch=main"]);
    git(&lib, &["commit", "--quiet", "--allow-empty", "-m", "Start"]);
    let file = ["-c", "protocol.file.allow=always"];
    let lib_path = lib.to_string_lossy().into_owned();
    git(
        &fixture.clone,
        &[
            file[0],
            file[1],
            "submodule",
            "add",
            "--quiet",
            &lib_path,
            "lib",
        ],
    );
    git(&fixture.clone, &["commit", "--quiet", "-m", "Lib"]);
    git(&fixture.clone, &["push", "--quiet", "origin", "main"]);
    // The submodule's origin in the clone answers nothing, so a fetch that
    // contacts it fails.
    let unreachable = "http://127.0.0.1:9/lib";
    git(
        &fixture.clone,
        &["config", "submodule.lib.url", unreachable],
    );
    git(
        &fixture.clone.join("lib"),
        &["remote", "set-url", "origin", unreachable],
    );
    // A second clone moves the submodule to a commit that only it holds.
    git(&root, &["clone", "--quiet", "origin.git", "other"]);
    let other = root.join("other");
    git(
        &other,
        &[file[0], file[1], "submodule", "update", "--quiet", "--init"],
    );
    git(
        &other.join("lib"),
        &["commit", "--quiet", "--allow-empty", "-m", "Moved"],
    );
    git(&other, &["commit", "--quiet", "-am", "Move lib"]);
    git(&other, &["push", "--quiet", "origin", "main"]);
    Git.fetch(&fixture.clone)
        .unwrap_or_else(|error| panic!("{error:?}"));
}

#[test]
fn a_clone_of_an_origin_without_commits_has_an_empty_origin() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    git(
        &root,
        &[
            "init",
            "--quiet",
            "--bare",
            "--initial-branch=main",
            "origin.git",
        ],
    );
    git(&root, &["clone", "--quiet", "origin.git", "app"]);
    let clone = root.join("app");
    Git.fetch(&clone).unwrap();
    let error = Git.base(&clone).unwrap_err();
    assert!(matches!(error, Error::EmptyOrigin { .. }), "{error:?}");
}

#[test]
fn an_origin_with_branches_but_no_default_branch_has_no_default_branch() {
    let fixture = fixture();
    git(
        &fixture.clone,
        &["remote", "set-head", "origin", "--delete"],
    );
    git(
        &fixture.clone,
        &[
            "update-ref",
            "refs/remotes/origin/work",
            "refs/remotes/origin/main",
        ],
    );
    git(
        &fixture.clone,
        &["update-ref", "-d", "refs/remotes/origin/main"],
    );
    let error = Git.base(&fixture.clone).unwrap_err();
    assert!(matches!(error, Error::NoDefaultBranch { .. }), "{error:?}");
}

#[test]
fn a_path_tracks_a_file_only_when_the_repository_tracks_that_file_or_one_below_it() {
    let fixture = fixture();
    write(fixture.clone.join(".git/info/exclude"), "dist/\ntarget/\n");
    fs::create_dir_all(fixture.clone.join("dist")).unwrap();
    write(fixture.clone.join("dist/kept.txt"), "tracked");
    git(&fixture.clone, &["add", "--force", "dist/kept.txt"]);
    fs::create_dir_all(fixture.clone.join("target")).unwrap();
    write(fixture.clone.join("target/out"), "built");
    write(fixture.clone.join("a*b"), "a file whose name holds a star");
    assert!(Git.tracks(&fixture.clone, "dist/").unwrap());
    assert!(Git.tracks(&fixture.clone, "dist/kept.txt").unwrap());
    assert!(!Git.tracks(&fixture.clone, "target/").unwrap());
    assert!(!Git.tracks(&fixture.clone, "*").unwrap());
}

/// The most time that a fetch which ssh refuses may take: far less than
/// [`crate::FETCH_DEADLINE`], so a fetch that waited on a question until
/// the deadline ended it fails the test.
const AT_ONCE: std::time::Duration = std::time::Duration::from_secs(20);

#[test]
fn a_fetch_over_ssh_that_would_prompt_fails_at_once_and_names_the_remote() {
    let fixture = fixture();
    let ssh = fake_ssh(fixture.dir.path(), &fixture.origin);
    git(&fixture.clone, &["remote", "set-url", "origin", SSH_ORIGIN]);
    git(
        &fixture.clone,
        &["config", "core.sshCommand", &ssh.command("deny")],
    );
    let started = std::time::Instant::now();
    let error = Git.fetch(&fixture.clone).unwrap_err();
    assert!(started.elapsed() < AT_ONCE, "{:?}", started.elapsed());
    assert_eq!(error.ssh_host(), Some("example.invalid"));
    let Error::SshRefused {
        ref remote,
        refusal,
        ..
    } = error
    else {
        panic!("{error:?}\n{}", ssh.logged());
    };
    assert_eq!(remote.to_string(), SSH_ORIGIN);
    assert_eq!(refusal, crate::SshRefusal::AuthenticationFailed);
    let logged = ssh.logged();
    assert!(logged.contains("args: deny "), "{logged}");
    assert!(!logged.contains("BatchMode"), "{logged}");
    assert!(logged.contains("SSH_ASKPASS=false\n"), "{logged}");
    assert!(logged.contains("SSH_ASKPASS_REQUIRE=force\n"), "{logged}");
}

#[test]
fn a_mirror_fetch_over_ssh_whose_host_key_is_unknown_names_the_host() {
    let fixture = fixture();
    let ssh = fake_ssh(fixture.dir.path(), &fixture.origin);
    let mirror = fixture.dir.path().join("mirror.git");
    Git.prepare_mirror(&mirror).unwrap();
    git(
        &mirror,
        &[
            "--git-dir=.",
            "config",
            "core.sshCommand",
            &ssh.command("unknown"),
        ],
    );
    let started = std::time::Instant::now();
    let error = Git
        .fetch_mirror(&mirror, &by_person(&remote(SSH_ORIGIN)), "main")
        .unwrap_err();
    assert!(started.elapsed() < AT_ONCE, "{:?}", started.elapsed());
    assert_eq!(error.ssh_host(), Some("example.invalid"));
    let Error::SshRefused {
        refusal,
        ref message,
        ..
    } = error
    else {
        panic!("{error:?}\n{}", ssh.logged());
    };
    assert_eq!(refusal, crate::SshRefusal::HostKeyUnverified);
    assert_eq!(message, "Host key verification failed.");
}

#[test]
fn a_fetch_over_ssh_that_the_fake_server_accepts_succeeds() {
    let fixture = fixture();
    let ssh = fake_ssh(fixture.dir.path(), &fixture.origin);
    let latest = advance_origin(&fixture);
    git(&fixture.clone, &["remote", "set-url", "origin", SSH_ORIGIN]);
    git(
        &fixture.clone,
        &["config", "core.sshCommand", &ssh.command("accept")],
    );
    Git.fetch(&fixture.clone)
        .unwrap_or_else(|error| panic!("{error:?}\n{}", ssh.logged()));
    let fetched = git(&fixture.clone, &["rev-parse", "refs/remotes/origin/main"]);
    assert_eq!(fetched.trim(), latest);
    assert!(ssh.logged().contains("args: accept "), "{}", ssh.logged());
}

#[test]
fn the_patch_id_commands_let_ssh_ask_nothing_and_start_no_monitor() {
    let fixture = fixture();
    let commands = super::detached::patch_id_commands(
        super::Reads::found_from(&fixture.clone),
        &["HEAD".to_owned()],
    );
    let args: Vec<_> = commands[0].get_args().collect();
    assert!(
        args.contains(&std::ffi::OsStr::new("core.fsmonitor=false")),
        "{args:?}"
    );
    for command in commands {
        let envs: Vec<_> = command.get_envs().collect();
        for (name, value) in [
            ("GIT_TERMINAL_PROMPT", "0"),
            ("SSH_ASKPASS_REQUIRE", "force"),
            ("SSH_ASKPASS", "false"),
        ] {
            assert!(
                envs.contains(&(
                    std::ffi::OsStr::new(name),
                    Some(std::ffi::OsStr::new(value))
                )),
                "{name}={value} is missing from {envs:?}"
            );
        }
    }
}

/// Returns `sh -c <script>`, which stands in for a git of the patch-id
/// pipeline that does not exec.
fn stand_in(script: &str) -> std::process::Command {
    #[expect(
        clippy::disallowed_methods,
        reason = "the test hands the patch-id pipeline a stand-in for git"
    )]
    let mut command = std::process::Command::new("/bin/sh");
    command.args(["-c", script]);
    command
}

/// Returns the process id that a stand-in wrote to `file`, once it is
/// there.
fn written_pid(file: &std::path::Path) -> i32 {
    for _ in 0..100 {
        if let Ok(text) = fs::read_to_string(file)
            && let Ok(pid) = text.trim().parse()
        {
            return pid;
        }
        crate::clock::pause(std::time::Duration::from_millis(50));
    }
    panic!("no process id in {}", file.display());
}

/// Reports whether the process `pid` is gone within five seconds.
fn gone_soon(pid: i32) -> bool {
    let pid = rustix::process::Pid::from_raw(pid).unwrap();
    let gone = (0..100).any(|_| {
        let gone = rustix::process::test_kill_process(pid).is_err();
        if !gone {
            crate::clock::pause(std::time::Duration::from_millis(50));
        }
        gone
    });
    if !gone {
        let _ = rustix::process::kill_process(pid, rustix::process::Signal::KILL);
    }
    gone
}

#[test]
fn a_patch_id_run_past_its_deadline_leaves_neither_git_running() {
    let fixture = fixture();
    let files = fixture.dir.path();
    let (log, patch_id) = (files.join("log.pid"), files.join("patch-id.pid"));
    let commands = [&log, &patch_id]
        .map(|file| stand_in(&format!("sleep 30 & echo $! > '{}'; wait", file.display())));
    let error = super::detached::patch_ids_within(
        &fixture.clone,
        commands,
        None,
        std::time::Duration::from_millis(500),
    )
    .unwrap_err();
    assert!(matches!(error, Error::TimedOut { .. }), "{error:?}");
    for file in [&log, &patch_id] {
        assert!(
            gone_soon(written_pid(file)),
            "the child that {} names outlived the run",
            file.display()
        );
    }
}

#[test]
fn a_git_command_whose_descendant_keeps_its_output_open_returns_once_git_exits() {
    let fixture = fixture();
    let begun = std::time::Instant::now();
    let finished = super::run_with(
        &fixture.clone,
        ["-c", "alias.hold=!sleep 20 & echo held", "hold"],
        &[],
        "hold",
        super::LOCAL_DEADLINE,
        super::MOST_OUTPUT_BYTES,
    )
    .unwrap();
    let took = begun.elapsed();
    assert!(finished.status.success());
    assert_eq!(finished.stdout, "held\n");
    assert!(took < std::time::Duration::from_secs(3), "took {took:?}");
}

#[test]
fn a_git_command_runs_in_mxvs_own_process_group() {
    let fixture = fixture();
    let finished = super::run_with(
        &fixture.clone,
        ["-c", "alias.group=!ps -o pgid= -p $$", "group"],
        &[],
        "group",
        super::LOCAL_DEADLINE,
        super::MOST_OUTPUT_BYTES,
    )
    .unwrap();
    assert!(finished.status.success(), "{}", finished.stderr);
    let own = rustix::process::getpgrp().as_raw_nonzero().get();
    assert_eq!(finished.stdout.trim().parse::<i32>().unwrap(), own);
}

#[test]
fn a_git_command_past_its_deadline_fails_as_timed_out_soon_after_the_deadline() {
    let fixture = fixture();
    let deadline = std::time::Duration::from_millis(300);
    let begun = std::time::Instant::now();
    let error = super::run_with(
        &fixture.clone,
        ["-c", "alias.stall=!sleep 20", "stall"],
        &[],
        "stall",
        deadline,
        super::MOST_OUTPUT_BYTES,
    )
    .err()
    .unwrap();
    let took = begun.elapsed();
    assert!(matches!(error, Error::TimedOut { .. }), "{error:?}");
    assert!(
        took < deadline + std::time::Duration::from_secs(2),
        "took {took:?}"
    );
}

#[test]
fn a_mirror_records_the_url_it_fetched_from_with_its_user_and_without_a_password() {
    let fixture = fixture();
    let ssh = fake_ssh(fixture.dir.path(), &fixture.origin);
    let mirror = fixture.dir.path().join("mirror.git");
    assert_eq!(Git.mirror_origin(&mirror).unwrap(), None);
    Git.prepare_mirror(&mirror).unwrap();
    assert_eq!(Git.mirror_origin(&mirror).unwrap(), None);
    git(
        &mirror,
        &[
            "--git-dir=.",
            "config",
            "core.sshCommand",
            &ssh.command("accept"),
        ],
    );
    Git.fetch_mirror(
        &mirror,
        &by_person(&remote("ssh://deploy:hunter2@example.invalid/acme/app.git")),
        "main",
    )
    .unwrap_or_else(|error| panic!("{error:?}\n{}", ssh.logged()));
    assert_eq!(
        Git.mirror_origin(&mirror).unwrap().as_deref(),
        Some("ssh://deploy@example.invalid/acme/app.git")
    );
    Git.fetch_mirror(
        &mirror,
        &by_person(&remote("git@example.invalid:acme/app.git")),
        "main",
    )
    .unwrap_or_else(|error| panic!("{error:?}\n{}", ssh.logged()));
    assert_eq!(
        Git.mirror_origin(&mirror).unwrap().as_deref(),
        Some("git@example.invalid:acme/app.git")
    );
    let config = std::fs::read_to_string(mirror.join("config")).unwrap();
    assert!(!config.contains("hunter2"), "{config}");
    let fetch_head = std::fs::read_to_string(mirror.join("FETCH_HEAD")).unwrap();
    assert!(!fetch_head.contains("hunter2"), "{fetch_head}");
}

#[test]
fn a_mirror_records_no_address_that_a_committed_file_chose() {
    let fixture = fixture();
    let mirror = fixture.dir.path().join("mirror.git");
    Git.prepare_mirror(&mirror).unwrap();
    let path = fixture.origin.display().to_string();
    let committed = Address {
        url: remote(&format!("file://{path}")),
        chosen_by: ChosenBy::Committed,
    };

    Git.fetch_mirror(&mirror, &committed, "main").unwrap();
    assert_eq!(
        Git.mirror_default(&mirror).unwrap().as_deref(),
        Some("main")
    );
    assert_eq!(Git.mirror_origin(&mirror).unwrap(), None);

    Git.fetch_mirror(&mirror, &by_person(&remote(&path)), "main")
        .unwrap();
    Git.fetch_mirror(&mirror, &committed, "main").unwrap();
    assert_eq!(Git.mirror_origin(&mirror).unwrap(), Some(path));
}

#[test]
fn a_mirror_that_records_a_refused_address_fails_once_for_a_committed_file_too() {
    let fixture = fixture();
    let mirror = fixture.dir.path().join("mirror.git");
    Git.prepare_mirror(&mirror).unwrap();
    let committed = Address {
        url: remote(&fixture.origin.display().to_string()),
        chosen_by: ChosenBy::Committed,
    };
    let refused = "ssh://a@[b.invalid]@example.invalid/a";
    git(&mirror, &["--git-dir=.", "config", "mxv.origin", refused]);

    let error = Git.fetch_mirror(&mirror, &committed, "main").unwrap_err();
    assert!(
        matches!(
            error,
            Error::MirrorFetchFailed {
                record_removed: true,
                ..
            }
        ),
        "{error:?}"
    );
    Git.fetch_mirror(&mirror, &committed, "main").unwrap();
    assert_eq!(Git.mirror_origin(&mirror).unwrap(), None);
}

#[test]
fn a_mirror_keeps_no_part_of_a_password_with_an_at_sign_and_its_fetch_has_a_time() {
    let fixture = fixture();
    let ssh = fake_ssh(fixture.dir.path(), &fixture.origin);
    let mirror = fixture.dir.path().join("mirror.git");
    Git.prepare_mirror(&mirror).unwrap();
    let command = ssh.command("accept");
    git(
        &mirror,
        &["--git-dir=.", "config", "core.sshCommand", &command],
    );
    assert_eq!(crate::mirror::fetched_at(&mirror), None);
    let url = remote("ssh://git:pl4nt@m1d t41l@example.invalid/acme/app");
    Git.fetch_mirror(&mirror, &by_person(&url), "main").unwrap();
    for file in ["config", "FETCH_HEAD"] {
        let text = crate::store::read_to_string(mirror.join(file)).unwrap();
        assert!(!text.contains("t41l"), "{file}: {text}");
    }
    assert!(crate::mirror::fetched_at(&mirror).is_some());
}

#[test]
fn a_mirror_that_records_a_refused_address_fails_once_and_then_fetches_the_origin_again() {
    let fixture = fixture();
    let ssh = fake_ssh(fixture.dir.path(), &fixture.origin);
    let mirror = fixture.dir.path().join("mirror.git");
    Git.prepare_mirror(&mirror).unwrap();
    let config = |args: &[&str]| git(&mirror, &[&["--git-dir=."], args].concat());
    config(&["config", "core.sshCommand", &ssh.command("accept")]);
    let url = remote(SSH_ORIGIN);
    Git.fetch_mirror(&mirror, &by_person(&url), "main").unwrap();
    config(&["update-ref", "refs/heads/stale", "refs/heads/main"]);
    config(&[
        "config",
        "mxv.origin",
        "ssh://a@[b.invalid]@example.invalid/a",
    ]);

    assert_eq!(Git.mirror_default(&mirror).unwrap(), None);
    let error = Git
        .fetch_mirror(&mirror, &by_person(&url), "main")
        .unwrap_err();
    let Error::MirrorFetchFailed {
        message,
        record_removed,
        ..
    } = &error
    else {
        panic!("{error:?}");
    };
    assert!(record_removed, "{error:?}");
    assert!(
        message.contains("an address mxv does not accept"),
        "{message}"
    );
    assert_eq!(Git.mirror_origin(&mirror).unwrap(), None);

    Git.fetch_mirror(&mirror, &by_person(&url), "main").unwrap();
    assert_eq!(
        Git.mirror_origin(&mirror).unwrap().as_deref(),
        Some(SSH_ORIGIN)
    );
    assert_eq!(
        Git.mirror_default(&mirror).unwrap().as_deref(),
        Some("main")
    );
    let heads = config(&["for-each-ref", "--format=%(refname)", "refs/heads"]);
    assert_eq!(heads.trim(), "refs/heads/main");
}

/// Returns the origin `url` of a repository, as `Backend::origin_url` reads
/// it.
fn remote(url: &str) -> crate::GitRemote {
    crate::RepoUrl::from_remote(url).unwrap()
}

/// Writes a config file of the person's own into `dir` that holds `text`,
/// and runs `body` with git reading it as the person's global config, and
/// no system config.
fn with_persons_config<T>(dir: &std::path::Path, text: &str, body: impl FnOnce() -> T) -> T {
    with_persons_config_and_env(dir, text, &[], body)
}

/// Runs `body` as [`with_persons_config`] does, with `variables` also in
/// git's environment.
fn with_persons_config_and_env<T>(
    dir: &std::path::Path,
    text: &str,
    variables: &[(&str, &str)],
    body: impl FnOnce() -> T,
) -> T {
    let file = dir.join("person.gitconfig");
    write(&file, text);
    let file = file.display().to_string();
    let mut all = vec![
        ("GIT_CONFIG_GLOBAL", file.as_str()),
        ("GIT_CONFIG_NOSYSTEM", "1"),
    ];
    all.extend_from_slice(variables);
    with_env(&all, body)
}

/// Points the origin of `clone` at an http URL whose host does not exist.
fn http_origin(clone: &std::path::Path) {
    git(
        clone,
        &[
            "remote",
            "set-url",
            "origin",
            "http://example.invalid/acme/app.git",
        ],
    );
}

/// Returns the message of a failed fetch.
fn message_of(error: &Error) -> &str {
    let Error::CommandFailed { message, .. } = error else {
        panic!("{error:?}");
    };
    message
}

#[test]
fn a_fetch_contacts_the_origin_and_not_a_proxy_that_the_clones_own_config_names() {
    let fixture = fixture();
    http_origin(&fixture.clone);
    git(
        &fixture.clone,
        &["config", "http.proxy", "http://127.0.0.1:1"],
    );
    git(
        &fixture.clone,
        &["config", "remote.origin.proxy", "http://127.0.0.1:1"],
    );
    let error =
        with_persons_config(fixture.dir.path(), "", || Git.fetch(&fixture.clone)).unwrap_err();
    assert_eq!(
        message_of(&error),
        "git could not find example.invalid by its name"
    );
}

#[test]
fn a_fetch_that_cannot_reach_the_persons_proxy_names_the_proxy_without_its_password() {
    let fixture = fixture();
    http_origin(&fixture.clone);
    let error = with_persons_config(
        fixture.dir.path(),
        "[http]\n\tproxy = http://someone:pl4nt@127.0.0.1:1\n",
        || Git.fetch(&fixture.clone),
    )
    .unwrap_err();
    assert_eq!(
        message_of(&error),
        "git could not connect to the proxy \"127.0.0.1:1\" that git's settings name for example.invalid"
    );
}

#[test]
fn a_fetch_in_a_clone_that_names_a_proxy_uses_the_proxy_that_the_person_names_for_origins_host_pattern()
 {
    let fixture = fixture();
    http_origin(&fixture.clone);
    git(
        &fixture.clone,
        &["config", "http.proxy", "http://127.0.0.1:2"],
    );
    let error = with_persons_config(
        fixture.dir.path(),
        "[http \"http://*.invalid\"]\n\tproxy = http://someone:pl4nt@127.0.0.1:1\n",
        || Git.fetch(&fixture.clone),
    )
    .unwrap_err();
    assert_eq!(
        message_of(&error),
        "git could not connect to the proxy \"127.0.0.1:1\" that git's settings name for example.invalid"
    );
}

#[test]
fn a_fetch_that_no_proxy_sends_past_the_persons_proxy_names_the_origin_it_could_not_find() {
    let fixture = fixture();
    http_origin(&fixture.clone);
    let error = with_persons_config_and_env(
        fixture.dir.path(),
        "[http]\n\tproxy = http://127.0.0.1:1\n",
        &[("no_proxy", "example.invalid")],
        || Git.fetch(&fixture.clone),
    )
    .unwrap_err();
    assert_eq!(
        message_of(&error),
        "git could not find example.invalid by its name"
    );
}

#[test]
fn a_fetch_that_no_proxy_sends_past_the_persons_proxy_names_the_origin_it_could_not_connect_to() {
    let fixture = fixture();
    git(
        &fixture.clone,
        &[
            "remote",
            "set-url",
            "origin",
            "http://127.0.0.1:2/acme/app.git",
        ],
    );
    let error = with_persons_config_and_env(
        fixture.dir.path(),
        "[http]\n\tproxy = http://127.0.0.1:1\n",
        &[("NO_PROXY", "127.0.0.1")],
        || Git.fetch(&fixture.clone),
    )
    .unwrap_err();
    assert_eq!(message_of(&error), "git could not connect to 127.0.0.1:2");
}

#[test]
fn a_fetch_in_a_clone_whose_config_is_too_long_to_read_uses_the_proxy_that_the_person_names() {
    let fixture = fixture();
    http_origin(&fixture.clone);
    // A value of 1 MiB makes the listing of the clone's config longer than
    // mxv reads, so mxv cannot tell which proxy the clone names.
    let config = fixture.clone.join(".git/config");
    let mut text = fs::read_to_string(&config).unwrap();
    text.push_str(&format!("[mxv]\n\tpadding = {}\n", "x".repeat(1024 * 1024)));
    write(&config, &text);
    git(
        &fixture.clone,
        &["config", "http.proxy", "http://127.0.0.1:2"],
    );
    let error = with_persons_config(
        fixture.dir.path(),
        "[http]\n\tproxy = http://someone:pl4nt@127.0.0.1:1\n",
        || Git.fetch(&fixture.clone),
    )
    .unwrap_err();
    assert_eq!(
        message_of(&error),
        "git could not connect to the proxy \"127.0.0.1:1\" that git's settings name for example.invalid"
    );
}

#[test]
fn a_fetch_in_a_clone_that_names_a_proxy_uses_the_proxy_of_the_environment_when_the_persons_config_names_none()
 {
    let fixture = fixture();
    http_origin(&fixture.clone);
    git(
        &fixture.clone,
        &["config", "http.proxy", "http://127.0.0.1:2"],
    );
    let error = with_persons_config_and_env(
        fixture.dir.path(),
        "",
        &[("http_proxy", "http://127.0.0.1:1")],
        || Git.fetch(&fixture.clone),
    )
    .unwrap_err();
    assert_eq!(
        message_of(&error),
        "git could not connect to the proxy \"127.0.0.1:1\" that git's settings name for example.invalid"
    );
}

#[test]
fn a_fetch_does_not_run_when_mxv_can_read_neither_the_clones_config_nor_the_persons() {
    let fixture = fixture();
    http_origin(&fixture.clone);
    let trace = fixture.dir.path().join("trace");
    let trace_path = trace.display().to_string();
    // A section that never ends makes every git command that reads the
    // person's config fail.
    let error = with_persons_config_and_env(
        fixture.dir.path(),
        "[http\n",
        &[("GIT_TRACE", trace_path.as_str())],
        || Git.fetch(&fixture.clone),
    )
    .unwrap_err();
    assert_eq!(
        message_of(&error),
        "mxv could not read git's settings, so it did not start the fetch"
    );
    let traced = fs::read_to_string(&trace).unwrap_or_default();
    assert!(!traced.contains("git fetch"), "{traced}");
}

#[test]
fn a_fetch_in_a_clone_that_names_a_proxy_uses_the_persons_proxy_for_the_url_that_insteadof_gives_origin()
 {
    let fixture = fixture();
    git(
        &fixture.clone,
        &[
            "remote",
            "set-url",
            "origin",
            "git@example.invalid:acme/app.git",
        ],
    );
    git(
        &fixture.clone,
        &["config", "http.proxy", "http://127.0.0.1:2"],
    );
    let rewrite = "[url \"https://example.invalid/\"]\n\tinsteadOf = git@example.invalid:\n";
    let through_environment = with_persons_config_and_env(
        fixture.dir.path(),
        rewrite,
        &[("https_proxy", "http://127.0.0.1:1")],
        || Git.fetch(&fixture.clone),
    )
    .unwrap_err();
    let through_config = with_persons_config(
        fixture.dir.path(),
        &format!("{rewrite}[http]\n\tproxy = http://127.0.0.1:3\n"),
        || Git.fetch(&fixture.clone),
    )
    .unwrap_err();
    assert_eq!(
        message_of(&through_environment),
        "git could not connect to the proxy \"127.0.0.1:1\" that git's settings name for example.invalid"
    );
    assert_eq!(
        message_of(&through_config),
        "git could not connect to the proxy \"127.0.0.1:3\" that git's settings name for example.invalid"
    );
}

/// Writes a program named `git` into `dir` that exits with status 2 when
/// its arguments hold `failing`, and runs the real git otherwise, and
/// returns the `PATH` that finds it first.
fn failing_git(dir: &std::path::Path, failing: &str) -> String {
    use std::os::unix::fs::PermissionsExt as _;
    let exec_path = git(dir, &["--exec-path"]);
    let real = std::path::Path::new(exec_path.trim()).join("git");
    let bin = dir.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let program = bin.join("git");
    write(
        &program,
        format!(
            "#!/bin/sh\ncase \" $* \" in\n*'{failing}'*) exit 2 ;;\nesac\nexec '{}' \"$@\"\n",
            real.display()
        ),
    );
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    #[expect(
        clippy::disallowed_methods,
        reason = "the test puts its program before the PATH that git is found on"
    )]
    let path = std::env::var("PATH").unwrap_or_default();
    format!("{}:{path}", bin.display())
}

#[test]
fn a_fetch_does_not_run_when_mxv_fails_to_read_a_proxy_variable() {
    let fixture = fixture();
    http_origin(&fixture.clone);
    git(
        &fixture.clone,
        &["config", "http.proxy", "http://127.0.0.1:2"],
    );
    let path = failing_git(fixture.dir.path(), "--config-env=mxv.variable=");
    let error = with_persons_config_and_env(
        fixture.dir.path(),
        "",
        &[
            ("PATH", path.as_str()),
            ("http_proxy", "http://127.0.0.1:1"),
        ],
        || Git.fetch(&fixture.clone),
    )
    .unwrap_err();
    assert_eq!(
        message_of(&error),
        "mxv could not read git's settings, so it did not start the fetch"
    );
}

#[test]
fn a_fetch_does_not_run_when_mxv_fails_to_match_the_persons_proxy_to_origin() {
    let fixture = fixture();
    http_origin(&fixture.clone);
    git(
        &fixture.clone,
        &["config", "http.proxy", "http://127.0.0.1:2"],
    );
    let path = failing_git(fixture.dir.path(), "--get-urlmatch");
    let error = with_persons_config_and_env(
        fixture.dir.path(),
        "[http \"http://example.invalid\"]\n\tproxy = http://127.0.0.1:1\n",
        &[("PATH", path.as_str())],
        || Git.fetch(&fixture.clone),
    )
    .unwrap_err();
    assert_eq!(
        message_of(&error),
        "mxv could not read git's settings, so it did not start the fetch"
    );
}

#[test]
fn a_fetch_in_a_worktree_of_the_persons_repository_uses_the_proxy_of_that_repositorys_config() {
    let fixture = fixture();
    http_origin(&fixture.clone);
    git(
        &fixture.clone,
        &["config", "http.proxy", "http://127.0.0.1:1"],
    );
    let worktree = fixture.dir.path().join("worktree");
    git(
        &fixture.clone,
        &[
            "worktree",
            "add",
            "--quiet",
            "--detach",
            &worktree.display().to_string(),
        ],
    );
    let error = with_persons_config(fixture.dir.path(), "", || Git.fetch(&worktree)).unwrap_err();
    assert_eq!(
        message_of(&error),
        "git could not connect to the proxy \"127.0.0.1:1\" that git's settings name for example.invalid"
    );
}
