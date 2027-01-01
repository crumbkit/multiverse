//! The reads of an archive that overlap: which ones do, what each of them
//! may not disturb, and that a change in between still refuses the archive.

#![expect(
    clippy::disallowed_methods,
    reason = "the tests read the files and directories that they and the code under test write"
)]

use std::sync::{Condvar, Mutex};
use std::time::Duration;

use super::*;
use crate::workspaces::tests::Scripted;

/// The clones `app` and `web` in the workspace `triage`.
struct Two {
    setup: Setup,
    _web: Fixture,
}

impl Two {
    fn new() -> Self {
        let setup = setup();
        let web = fixture_named("web");
        let repos = [Repo::new(&setup.fixture.clone), Repo::new(&web.clone)];
        setup
            .workspaces
            .create_repos(&setup.root, &name(), &repos, Mode::Change, None)
            .unwrap();
        Self { setup, _web: web }
    }

    fn checkouts(&self) -> [PathBuf; 2] {
        ["app", "web"].map(|folder| self.setup.root.join("triage").join(folder))
    }

    /// Returns the workspaces with `before_read` before each read.
    fn scripted(&self, before_read: fn(&str, &Path) -> Option<Error>) -> Workspaces<Scripted> {
        let mut backend = Scripted::plain();
        backend.before_read = before_read;
        Workspaces::new(
            Store::new(self.setup.base.join("state")),
            backend,
            self.setup.base.join("mirrors"),
        )
    }

    /// Returns what the directory of the archive holds whose name starts as
    /// that of a temporary index does.
    fn indexes(&self) -> Vec<String> {
        fs::read_dir(self.setup.archives.dir_of(&name()))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .filter(|name| name.starts_with("wip."))
            .collect()
    }
}

/// Reports whether `checkout` is one that the archive moved aside.
fn is_held(checkout: &Path) -> bool {
    checkout.to_string_lossy().ends_with("-archiving")
}

/// Lets reads go on two at a time.
struct Pairs(Mutex<usize>, Condvar);

impl Pairs {
    const fn new() -> Self {
        Self(Mutex::new(0), Condvar::new())
    }

    /// Waits until a second read has come too, and fails the test when none
    /// has after 10 seconds.
    fn meet(&self) {
        let mut come = self.0.lock().unwrap();
        *come += 1;
        let wanted = come.next_multiple_of(2);
        self.1.notify_all();
        let (come, waited) = self
            .1
            .wait_timeout_while(come, Duration::from_secs(10), |come| *come < wanted)
            .unwrap();
        assert!(!waited.timed_out(), "read {come} was alone");
    }
}

#[test]
fn the_plans_and_the_first_snapshot_read_two_checkouts_at_the_same_time() {
    static CONCEALED: Pairs = Pairs::new();
    static WORK: Pairs = Pairs::new();
    let two = Two::new();
    let checkouts = two.checkouts();
    let before = checkouts.each_ref().map(|checkout| {
        leave_uncommitted_work(checkout);
        write(checkout.join("own.txt"), checkout.to_str().unwrap());
        status(checkout)
    });
    let workspaces = two.scripted(|read, checkout| {
        if is_held(checkout) {
            return None;
        }
        match read {
            // Each plan and the first snapshot reads this once per checkout.
            "concealed" => CONCEALED.meet(),
            "wip_trees" => WORK.meet(),
            _ => {}
        }
        None
    });
    let options = ArchiveOptions::default();
    let planned = workspaces
        .plan_archive(&two.setup.archives, &name(), options, Mode::Change)
        .unwrap();
    let ArchivePlanned::Ready(plan) = planned else {
        panic!("{planned:?}");
    };
    let outcome = workspaces.archive(&two.setup.archives, *plan).unwrap();
    let ArchiveOutcome::Retired { mut archive, .. } = outcome else {
        panic!("{outcome:?}");
    };
    // The plan, the snapshot and the plan inside the archive.
    assert_eq!(*CONCEALED.0.lock().unwrap(), 6);
    assert_eq!(*WORK.0.lock().unwrap(), 2);
    assert_eq!(two.indexes(), Vec::<String>::new());
    let folders: Vec<&str> = (archive.checkouts.iter())
        .map(|kept| kept.folder.as_str())
        .collect();
    assert_eq!(folders, ["app", "web"]);
    two.setup
        .workspaces
        .finish_archive(&two.setup.archives, &mut archive)
        .unwrap();
    two.setup.restore();
    for (checkout, before) in checkouts.iter().zip(before) {
        assert_eq!(status(checkout), before);
        assert_eq!(
            fs::read_to_string(checkout.join("own.txt")).unwrap(),
            checkout.to_str().unwrap(),
            "each checkout has its own work back"
        );
    }
}

#[test]
fn the_snapshot_after_the_move_reads_the_references_the_work_and_nothing_else_last() {
    static READS: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let two = Two::new();
    let workspaces = two.scripted(|read, checkout| {
        if is_held(checkout) && checkout.to_string_lossy().contains(".web.") {
            READS.lock().unwrap().push(read.to_owned());
        }
        None
    });
    let plan = two.setup.plan(ArchiveOptions::default());
    let outcome = workspaces.archive(&two.setup.archives, plan).unwrap();
    assert!(
        matches!(outcome, ArchiveOutcome::Retired { .. }),
        "{outcome:?}"
    );
    let mut reads = READS.lock().unwrap().clone();
    // These two overlap, and every later read sees what they could miss.
    reads[..2].sort();
    assert_eq!(
        reads,
        [
            "changes",
            "head",
            "concealed",
            "stashes",
            "unpushed_commits",
            "refs_under",
            "wip_trees"
        ]
    );
}

#[test]
fn when_both_checkouts_fail_the_first_one_in_the_record_is_reported() {
    static FAILED: Mutex<bool> = Mutex::new(false);
    static AGAIN: Condvar = Condvar::new();
    let two = Two::new();
    let workspaces = two.scripted(|read, checkout| {
        if read != "concealed" {
            return None;
        }
        if checkout.ends_with("web") {
            *FAILED.lock().unwrap() = true;
            AGAIN.notify_all();
        } else {
            // The first checkout fails after the second one.
            let failed = FAILED.lock().unwrap();
            let (mut failed, waited) = AGAIN
                .wait_timeout_while(failed, Duration::from_secs(10), |failed| !*failed)
                .unwrap();
            assert!(!waited.timed_out(), "the second checkout was not read");
            *failed = false;
        }
        Some(Error::TimedOut {
            operation: "ls-files",
            dir: checkout.to_path_buf(),
            deadline: Duration::from_secs(1),
        })
    });
    let first = &two.checkouts()[0];
    let of_first = |error: &Error| matches!(error, Error::TimedOut { dir, .. } if dir == first);
    let options = ArchiveOptions::default();
    let planned = workspaces
        .plan_archive(&two.setup.archives, &name(), options, Mode::Change)
        .unwrap_err();
    assert!(of_first(&planned), "{planned:?}");
    let plan = two.setup.plan(options);
    let archived = workspaces.archive(&two.setup.archives, plan).unwrap_err();
    assert!(of_first(&archived), "{archived:?}");
    assert!(two.setup.record().is_none(), "nothing was written");
}

#[test]
fn what_an_archive_cannot_keep_is_listed_in_the_order_of_the_checkouts() {
    let two = Two::new();
    for checkout in two.checkouts() {
        fs::create_dir(checkout.join("inner")).unwrap();
        git(&checkout.join("inner"), &["init", "--quiet"]);
    }
    let refusal = two.setup.refusal(ArchiveOptions::default());
    let ArchiveRefusal::Unkeepable(found) = refusal else {
        panic!("{refusal:?}");
    };
    let folders: Vec<&str> = found
        .items
        .iter()
        .map(|item| item.folder.as_str())
        .collect();
    assert_eq!(folders, ["app", "web"]);
}

/// Archives `app` and `web`, where `change` changes `web` once `app` is
/// deleted, which is after the first snapshot of `web` and before the second,
/// and expects a refusal that leaves `web` in its place with the change.
fn change_between_the_snapshots(change: fn(&Path), said: &str) {
    let two = Two::new();
    let [app, web] = two.checkouts();
    leave_uncommitted_work(&web);
    let plan = two.setup.plan(ArchiveOptions::default());
    let changed = web.clone();
    set_hook(move |step| {
        if step == "retired:app" {
            change(&changed);
        }
        Ok(())
    });
    let refusal = outcome_refusal(&two.setup, plan);
    clear_hook();
    assert!(refusal.contains("SourceChanged"), "{refusal}");
    assert!(refusal.contains("folder: \"web\""), "{refusal}");
    assert!(refusal.contains(said), "{refusal}");
    assert!(!app.exists(), "the first checkout is retired");
    assert!(web.join(".git").is_dir(), "the second one is in its place");
    // The rerun keeps the change.
    let before = status(&web);
    two.setup.archive();
    two.setup.restore();
    assert_eq!(status(&web), before);
}

#[test]
fn a_file_written_between_the_two_snapshots_of_the_second_checkout_refuses() {
    change_between_the_snapshots(
        |web| write(web.join("late.txt"), "late\n"),
        "new path: \\\"late.txt\\\"",
    );
}

#[test]
fn an_edit_between_the_two_snapshots_of_the_second_checkout_refuses() {
    change_between_the_snapshots(
        |web| write(web.join("edited.txt"), "edited again\n"),
        "the uncommitted work changed",
    );
}

#[test]
fn a_commit_between_the_two_snapshots_of_the_second_checkout_refuses() {
    change_between_the_snapshots(
        |web| {
            git(web, &["commit", "--quiet", "-m", "Late"]);
        },
        "HEAD moved",
    );
}

#[test]
fn an_archive_runs_no_signature_program_for_the_log_settings_of_the_person() {
    let setup = setup();
    setup.create();
    let checkout = setup.checkout();
    // A program that signs and verifies for git, and leaves a mark. It reads
    // all of its input, because git fails when it cannot write it all.
    let mark = setup.base.join("ran");
    let program = setup.base.join("gpg");
    let script = format!(
        "#!/bin/sh\ntouch '{}'\ncat > /dev/null\n\
         echo '[GNUPG:] SIG_CREATED ' >&2\n\
         echo '-----BEGIN PGP SIGNATURE-----'\n\
         echo '-----END PGP SIGNATURE-----'\n",
        mark.display()
    );
    write(&program, &script);
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    git(
        &checkout,
        &["config", "gpg.program", program.to_str().unwrap()],
    );
    git(&checkout, &["config", "commit.gpgSign", "true"]);
    git(&checkout, &["config", "log.showSignature", "true"]);
    let signed = leave_detached_commit(&checkout);
    fs::remove_file(&mark).unwrap();
    let archive = setup.archive();
    assert_eq!(
        archive.checkouts[0].kept.orphans,
        std::slice::from_ref(&signed)
    );
    assert!(!mark.exists(), "git ran the signature program");
    // The commit has a signature that the setting makes git verify.
    git(
        &archive.checkouts[0].mirror,
        &[
            "-c",
            &format!("gpg.program={}", program.display()),
            "-c",
            "log.showSignature=true",
            "log",
            "-1",
            &signed,
        ],
    );
    assert!(mark.exists());
}

#[test]
fn an_archive_deletes_the_temporary_indexes_that_a_killed_run_left() {
    let two = Two::new();
    for checkout in two.checkouts() {
        leave_uncommitted_work(&checkout);
    }
    let dir = two.setup.archives.dir_of(&name());
    fs::create_dir_all(&dir).unwrap();
    // The names of this version, with the lock files that git makes beside
    // them, and those of an older one.
    for left in [
        "wip.index",
        "wip.index.lock",
        "wip.index.1",
        "wip.index.1.0",
        "wip.index.1.1.lock",
    ] {
        write(dir.join(left), "half an index");
    }
    let archive = two.setup.archive();
    assert!(archive.checkouts.iter().all(|kept| kept.kept.wip.is_some()));
    assert_eq!(two.indexes(), Vec::<String>::new());
}
