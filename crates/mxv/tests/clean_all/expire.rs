//! `mxv clean --expire`, the only command that deletes an archive by its age,
//! and what the other commands say about such an archive.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;

use super::{Setup, names, program, reason, row, write};
use crate::support::{PATH, git};

/// The seconds of a day.
const DAY: u64 = 24 * 60 * 60;

/// The question for the archive `spike` alone, as the owner approved it.
const QUESTION: &str = "Archived more than 30 days ago, to be deleted for good:

  spike, archived 34 days ago
    service data, such as its local databases
    ignored file \"app/.env\"

Secrets saved for these workspaces in the login Keychain are deleted too. `mxv restore` cannot bring them back.

Delete 1 archive?";

/// The line of a dry run and of a run with `--yes` that names what goes with
/// every archive.
const WITH_EACH: &str = "With each archive go its pins, docker volumes, ignored files and service data, and the secrets saved for its workspace in the login Keychain.";

/// A kind of work that only an archive holds: the workspace's name, what makes
/// the work in its checkout, the reason of its row, and its `EXPIRES`.
type Work = (&'static str, fn(&Setup, &Path), &'static str, &'static str);

/// Returns the seconds since the Unix epoch.
fn now() -> u64 {
    #[expect(
        clippy::disallowed_methods,
        reason = "the test sets the time of an archive back from the real clock, which mxv reads"
    )]
    let now = SystemTime::now();
    now.duration_since(UNIX_EPOCH).unwrap().as_secs()
}

/// Returns 16 hex digits of the 64-bit FNV-1a hash of `text`, which phase
/// puts in the name of each docker volume of the workspace whose stable id
/// is `text`.
fn volume_hash(text: &str) -> String {
    let hash = text.bytes().fold(0xcbf2_9ce4_8422_2325, |hash: u64, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
    });
    format!("{hash:016x}")
}

/// Returns each file below `dir` with its bytes.
fn files(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut found = BTreeMap::new();
    let mut dirs = vec![dir.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(&dir).into_iter().flatten() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
            } else {
                let bytes = fs::read(&path).unwrap();
                found.insert(path, bytes);
            }
        }
    }
    found
}

impl Setup {
    fn record(&self, name: &str) -> PathBuf {
        self.root()
            .join("state/mxv/archives")
            .join(name)
            .join("archive.json")
    }

    fn read_record(&self, name: &str) -> Value {
        serde_json::from_str(&fs::read_to_string(self.record(name)).unwrap()).unwrap()
    }

    /// Changes the record of the archive `name`.
    fn change(&self, name: &str, change: impl FnOnce(&mut Value)) {
        let mut record = self.read_record(name);
        change(&mut record);
        write(&self.record(name), &record.to_string());
    }

    /// Makes the archive `name` look `days` days old.
    fn age(&self, name: &str, days: u64) {
        self.change(name, |record| {
            // An hour more than whole days, so a slow test sees the same day.
            record["time"] = (now() - days * DAY - DAY / 24).into();
        });
    }

    /// Archives the workspace `name`.
    fn put_away(&self, name: &str) {
        let (exit, document) = self.json(&["archive", "-w", name, "--yes"]);
        assert_eq!(exit, 0, "{document}");
    }

    /// Leaves an archive for each of `names`, with its age in days, whose
    /// change origin's `main` holds and whose mirror has fetched the merge.
    fn expired(&self, archives: &[(&str, u64)]) {
        for (name, _) in archives {
            self.merged(name, &[]);
            write(&self.checkout(name).join(".env"), "TOKEN=abc");
            self.put_away(name);
        }
        // The next workspace of the repository makes the mirror fetch.
        self.created("next", &[]);
        for (name, days) in archives {
            self.age(name, *days);
        }
    }

    /// Returns the pins of every archive, from the mirrors.
    fn pins(&self) -> String {
        let mirror = self.read_mirror();
        git(
            &self.root(),
            &[
                &format!("--git-dir={}", mirror.display()),
                "for-each-ref",
                "--format=%(refname) %(objectname)",
                "refs/mxv/archives/",
            ],
        )
    }

    /// Returns the mirror of the repository.
    fn read_mirror(&self) -> PathBuf {
        let (_, document) = self.json(&["show", "next"]);
        document["data"][0]["checkouts"][0]["mirror"]
            .as_str()
            .unwrap()
            .into()
    }

    /// Returns everything that the archives hold: their records and copies,
    /// their private tars, the service data and their pins.
    fn kept(&self) -> (BTreeMap<PathBuf, Vec<u8>>, String) {
        let mut all = files(&self.root().join("state/mxv/archives"));
        all.extend(files(&self.root().join("data/mxv/archives")));
        all.extend(files(&self.root().join("data/mxv/services")));
        (all, self.pins())
    }

    /// Says that containers of the archive `name` ran, and returns the
    /// workspace's stable id.
    fn ran_containers(&self, name: &str) -> String {
        self.change(name, |record| record["containers_ran"] = true.into());
        self.read_record(name)["workspace_id"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    /// Writes a stand-in for docker into the test's own `bin`. It lists one
    /// data volume of the workspace id `id`, and fails when it is asked about
    /// the id `silent`. It logs each call.
    fn docker(&self, id: &str, silent: &str) -> String {
        let volume = format!("phase-{}.data", volume_hash(id));
        let labels = serde_json::json!({
            "mxv.volume": "data",
            "mxv.workspace-id": id,
            "mxv.run-record": self.root().join(format!("state/mxv/phase/runs/{id}.json")),
        });
        program(
            &self.root().join("bin"),
            "docker",
            &format!(
                "#!/bin/sh\n\
                 echo \"$*\" >> '{log}'\n\
                 case \"$*\" in *'{silent}'*) echo 'docker does not answer' >&2; exit 1 ;; esac\n\
                 for last; do :; done\n\
                 case \"$1 $2\" in\n\
                 'volume ls') case \"$*\" in *'{id}'*) echo '{volume}' ;; esac ;;\n\
                 'volume inspect') echo '{labels}' ;;\n\
                 'container ls') ;;\n\
                 'volume rm') echo \"$last\" ;;\n\
                 *) echo 'the stand-in for docker has no answer' >&2; exit 1 ;;\n\
                 esac\n",
                log = self.root().join("docker.log").display(),
            ),
        );
        volume
    }

    /// Gives the archive `name` service data and two secrets in the directory
    /// that stands in for the login Keychain, and returns both directories.
    fn data_and_secrets(&self, name: &str) -> (PathBuf, PathBuf) {
        let record = self.read_record(name);
        let id = record["workspace_id"].as_str().unwrap();
        let services = self.root().join("data/mxv/services").join(id);
        write(&services.join("postgres/PG_VERSION"), "18\n");
        let secrets = self
            .root()
            .join("state/mxv/test-keychain")
            .join(format!("starmap.mxv-{id}"));
        write(&secrets.join("web/API_TOKEN"), "a-token");
        write(&secrets.join("web/SESSION_KEY"), "a-key");
        (services, secrets)
    }

    fn docker_calls(&self) -> String {
        fs::read_to_string(self.root().join("docker.log")).unwrap_or_default()
    }
}

#[test]
fn clean_all_yes_never_deletes_an_archive() {
    let setup = Setup::new();
    setup.config(
        "retain = \"1d\"\nmax_disposable = \"1B\"\nclean_idle = \"0s\"\narchive_idle = \"0\"\n",
    );
    setup.expired(&[("spike", 400)]);
    let before = setup.kept();
    assert!(before.0.len() > 1, "{before:?}");
    assert!(!before.1.is_empty());

    for (args, code) in [
        (&["clean", "--all", "--yes"][..], 0),
        (&["clean", "--all", "--disposable", "--yes"], 0),
        (&["clean", "next", "--yes"], 0),
        (&["clean", "spike", "--yes"], 1),
        (&["clean", "--over-limit", "--yes"], 0),
        (&["reclaim", "--need", "disk=1TiB"], 0),
        (&["reclaim", "--need", "disk=1TiB", "--disposable"], 0),
        (&["sweep", "--yes"], 0),
        (&["new", "later", "--repo", "app"], 0),
        (&["list", "--archived"], 0),
        (&["repair", "--orphans", "--yes"], 0),
        (&["clean", "--expire", "--dry-run"], 0),
    ] {
        let (exit, printed) = setup.text(args);
        assert_eq!(exit, code, "{args:?}: {printed}");
        assert_eq!(setup.kept(), before, "{args:?}: {printed}");
    }
    assert_eq!(setup.archived(), ["spike"]);

    // The same archive goes only with the flag.
    let (exit, document) = setup.json(&["clean", "--expire", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(setup.archived(), [""; 0]);
}

#[test]
fn clean_expire_deletes_an_archive_older_than_retain_after_the_question() {
    let setup = Setup::new();
    setup.expired(&[("spike", 34), ("young", 29)]);
    let (services, secrets) = setup.data_and_secrets("spike");
    let id = setup.read_record("spike")["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let tar = setup.root().join("data/mxv/archives").join(&id);
    assert!(tar.join("ignored.tar").is_file());
    let before = setup.kept();

    let (question, rest) = setup.answered("n", &["clean", "--expire"], &[]);

    let shown = question.replace("\r\n", "\n");
    let whole = format!("{QUESTION} [y/N]");
    assert!(shown.contains(&whole), "{shown}");
    assert!(!shown.contains("young"), "{shown}");
    assert_eq!(setup.kept(), before, "{rest}");
    assert!(secrets.join("web/API_TOKEN").is_file());

    let (_, rest) = setup.answered("y", &["clean", "--expire"], &[]);

    assert!(rest.contains("deleted"), "{rest}");
    assert!(rest.contains("by deleting 1 archive"), "{rest}");
    assert!(!rest.contains("ignored file"), "{rest}");
    assert_eq!(setup.archived(), ["young"]);
    assert!(!setup.record("spike").parent().unwrap().exists());
    assert!(!tar.exists());
    assert!(!services.exists());
    assert!(!secrets.exists());
    assert!(rest.contains("mxv deleted 2 secrets"), "{rest}");
    assert!(!rest.contains("a-token"), "{rest}");
    assert!(!rest.contains(WITH_EACH), "{rest}");
    assert!(!setup.pins().contains(&id), "{}", setup.pins());
    assert!(!setup.pins().is_empty(), "the pins of young stay");
}

#[test]
fn removing_an_archive_with_its_volumes_deletes_what_the_expiry_deletes() {
    // The README says that an archive goes as this removal deletes it.
    for args in [
        &["clean", "--expire", "--yes"][..],
        &["remove", "--archived", "spike", "--delete-volumes", "--yes"],
    ] {
        let setup = Setup::new();
        setup.expired(&[("spike", 34), ("young", 29)]);
        let id = setup.ran_containers("spike");
        let volume = setup.docker(&id, "nobody");
        let (services, secrets) = setup.data_and_secrets("spike");
        let archive = setup.read_record("spike")["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let tar = setup.root().join("data/mxv/archives").join(&archive);
        assert!(tar.join("ignored.tar").is_file());

        let (exit, printed) = setup.text(args);

        assert_eq!(exit, 0, "{args:?}: {printed}");
        assert_eq!(setup.archived(), ["young"], "{args:?}");
        let calls = setup.docker_calls();
        assert!(
            calls
                .lines()
                .any(|call| call.starts_with("volume rm") && call.ends_with(&volume)),
            "{args:?}: {calls}"
        );
        for gone in [&tar, &services, &secrets] {
            assert!(!gone.exists(), "{args:?}: {}", gone.display());
        }
        assert!(!setup.pins().contains(&archive), "{args:?}");
    }
}

#[test]
fn clean_expire_without_a_terminal_and_without_yes_deletes_nothing() {
    let setup = Setup::new();
    setup.expired(&[("spike", 34)]);
    let before = setup.kept();

    let (exit, document) = setup.json(&["clean", "--expire"]);

    assert_eq!(exit, 1, "{document}");
    assert_eq!(
        document["code"], "mxv::confirmation::needs_yes",
        "{document}"
    );
    assert_eq!(setup.kept(), before);
}

#[test]
fn clean_expire_dry_run_lists_would_delete_and_deletes_nothing() {
    let setup = Setup::new();
    setup.expired(&[("spike", 34), ("young", 29)]);
    let id = setup.ran_containers("spike");
    let volume = setup.docker(&id, "nobody");
    let before = setup.kept();
    let calls = setup.git_calls().lines().count();

    let (exit, document) = setup.json(&["clean", "--expire", "--dry-run"]);

    assert_eq!(exit, 0, "{document}");
    assert_eq!(names(&document), ["spike"]);
    let spike = row(&document, "spike");
    assert_eq!(spike["state"], "would_delete");
    assert_eq!(
        spike["reason"],
        "archived 34d ago, longer than retain (30d)"
    );
    assert!(spike["freed"].as_u64().unwrap() > 0, "{spike}");
    assert_eq!(spike["volumes"], serde_json::json!([volume]));
    assert_eq!(spike["ignored"], serde_json::json!(["app/.env"]));
    let (_, printed) = setup.text(&["clean", "--expire", "--dry-run"]);
    assert!(
        printed.contains(&format!("  docker volume \"{volume}\"")),
        "{printed}"
    );
    assert!(printed.contains("  ignored file \"app/.env\""), "{printed}");
    assert!(printed.contains("mxv would free"), "{printed}");
    assert!(printed.contains("by deleting 1 archive."), "{printed}");
    assert_eq!(setup.kept(), before);
    assert!(!setup.docker_calls().contains("volume rm"));
    let calls: Vec<String> = setup
        .git_calls()
        .lines()
        .skip(calls)
        .map(str::to_owned)
        .collect();
    assert!(
        calls.iter().all(|call| !call.contains(" fetch ")),
        "a dry run contacts no remote: {calls:?}"
    );
}

#[test]
fn clean_expire_keeps_each_archive_that_holds_work_found_nowhere_else_also_with_yes() {
    let setup = Setup::new();
    let work: [Work; 5] = [
        (
            "reports",
            |_, checkout| {
                for name in ["a", "b", "c"] {
                    write(&checkout.join(name), name);
                    git(checkout, &["add", "."]);
                    git(checkout, &["commit", "--quiet", "-m", name]);
                }
            },
            "archived 52d ago, but it holds 3 commits that exist only on this machine; do not delete it unless you no longer need those commits",
            "never: it holds local commits",
        ),
        (
            "edited",
            |_, checkout| write(&checkout.join("draft.md"), "a draft"),
            "archived 52d ago, but it holds uncommitted work that exists only on this machine; do not delete it unless you no longer need that work",
            "never: it holds uncommitted work",
        ),
        (
            "stashed",
            |_, checkout| {
                write(&checkout.join("draft.md"), "a draft");
                git(checkout, &["add", "."]);
                git(checkout, &["stash", "--quiet"]);
            },
            "archived 52d ago, but it holds 1 stash that exists only on this machine; do not delete it unless you no longer need that stash",
            "never: it holds stashes",
        ),
        (
            "branched",
            |_, checkout| {
                git(checkout, &["switch", "--quiet", "-c", "side"]);
                git(
                    checkout,
                    &["commit", "--quiet", "--allow-empty", "-m", "Side"],
                );
                git(checkout, &["switch", "--quiet", "branched"]);
            },
            "archived 52d ago, but it holds 1 local branch that exists only on this machine; do not delete it unless you no longer need that branch",
            "never: it holds local branches",
        ),
        (
            "noted",
            |setup, _| write(&setup.workspace("noted").join("notes.md"), "what I found"),
            "archived 52d ago, but it holds loose files from the workspace's folder that exist only on this machine; do not delete it unless you no longer need those files",
            "never: it holds loose files",
        ),
    ];
    for (name, make, ..) in work {
        let checkout = setup.created(name, &[]);
        make(&setup, &checkout);
        setup.put_away(name);
    }
    setup.expired(&[("spike", 34)]);
    for (name, ..) in work {
        setup.age(name, 52);
    }

    for args in [
        ["clean", "--expire", "--dry-run"],
        ["clean", "--expire", "--yes"],
    ] {
        let (exit, document) = setup.json(&args);
        assert_eq!(exit, 0, "{document}");
        assert_eq!(names(&document)[0], "spike", "deletions come first");
        for (name, _, why, _) in work {
            assert_eq!(row(&document, name)["state"], "kept", "{document}");
            assert_eq!(reason(&document, name), why);
            assert_eq!(row(&document, name)["freed"], 0);
        }
    }
    let mut left = setup.archived();
    left.sort();
    assert_eq!(left, ["branched", "edited", "noted", "reports", "stashed"]);
    let (_, document) = setup.json(&["list", "--archived"]);
    for (name, _, _, never) in work {
        assert_eq!(
            format!(
                "never: {}",
                row(&document, name)["expires"]["never"].as_str().unwrap()
            ),
            never
        );
        assert_eq!(row(&document, name)["expires"]["date"], Value::Null);
    }
    // With nothing to delete, the run asks nothing.
    let (exit, document) = setup.json(&["clean", "--expire"]);
    assert_eq!(exit, 0, "{document}");
}

#[test]
fn an_archive_of_pushed_commits_does_not_say_that_they_exist_only_on_this_machine() {
    let setup = Setup::new();
    let names = ["pushed", "deleted", "both"];
    // Each `mxv new` makes the mirror fetch, so every push comes after them.
    let checkouts = names.map(|name| setup.created(name, &[]));
    let commit = |checkout: &Path, message: &str| {
        git(
            checkout,
            &["commit", "--quiet", "--allow-empty", "-m", message],
        );
    };
    for (name, checkout) in names.iter().zip(&checkouts) {
        commit(checkout, &format!("Pushed from {name}"));
        git(checkout, &["push", "--quiet", "origin", "HEAD"]);
    }
    commit(&checkouts[2], "Local");
    for name in names {
        setup.put_away(name);
        setup.age(name, 52);
    }

    let one = (
        "archived 52d ago, but it holds 1 commit that mxv's own copy of origin does not hold, so this archive can hold the last copy; mxv updates that copy for the next workspace of the repository; do not delete the archive unless you no longer need that commit",
        "it holds commits that mxv's own copy of origin lacks",
    );
    let two = (
        "archived 52d ago, but it holds 1 commit that exists only on this machine, and 1 commit that mxv's own copy of origin does not hold, so this archive can hold the last copy; do not delete it unless you no longer need any of them",
        "it holds local commits, and commits that mxv's own copy of origin lacks",
    );
    let check = |expected: &[(&str, (&str, &str))]| {
        let (exit, cleaned) = setup.json(&["clean", "--expire", "--dry-run"]);
        assert_eq!(exit, 0, "{cleaned}");
        let (_, listed) = setup.json(&["list", "--archived"]);
        for (name, (why, never)) in expected {
            assert_eq!(row(&cleaned, name)["state"], "kept", "{cleaned}");
            assert_eq!(reason(&cleaned, name), *why);
            assert_eq!(row(&listed, name)["expires"]["never"], *never);
        }
        cleaned
    };
    check(&[("pushed", one), ("deleted", one), ("both", two)]);

    // The next workspace of the repository makes the mirror fetch. Origin
    // then holds one of the commits, and has lost another.
    git(
        &setup.root().join("origin.git"),
        &["branch", "--quiet", "-D", "deleted"],
    );
    setup.created("next", &[]);
    let cleaned = check(&[("deleted", one)]);
    assert_eq!(row(&cleaned, "pushed")["state"], "would_delete");
    assert_eq!(
        reason(&cleaned, "both"),
        "archived 52d ago, but it holds 1 commit that exists only on this machine; do not delete it unless you no longer need that commit"
    );
}

#[test]
fn an_archive_that_a_sweep_made_names_the_copy_of_origin_that_lacks_its_commit() {
    let setup = Setup::new();
    setup.merged("swept", &[]);
    // A sweep fetches origin in the clone, and finds the merge there. It does
    // not fetch the mirror.
    let (exit, swept) = setup.json(&["sweep", "--yes"]);
    assert_eq!(exit, 0, "{swept}");
    assert_eq!(row(&swept, "swept")["state"], "archived", "{swept}");
    setup.age("swept", 52);

    let (_, cleaned) = setup.json(&["clean", "--expire", "--dry-run"]);
    assert_eq!(
        reason(&cleaned, "swept"),
        "archived 52d ago, but it holds 1 commit that mxv's own copy of origin does not hold, so this archive can hold the last copy; mxv updates that copy for the next workspace of the repository; do not delete the archive unless you no longer need that commit"
    );
    setup.created("next", &[]);
    let (_, cleaned) = setup.json(&["clean", "--expire", "--dry-run"]);
    assert_eq!(row(&cleaned, "swept")["state"], "would_delete", "{cleaned}");
}

#[test]
fn an_archive_whose_mirror_is_gone_is_kept_with_the_reason() {
    let setup = Setup::new();
    setup.expired(&[("spike", 34)]);
    let mirror = setup.read_mirror();
    fs::rename(&mirror, setup.root().join("elsewhere.git")).unwrap();

    let (exit, document) = setup.json(&["clean", "--expire", "--yes"]);

    assert_eq!(exit, 0, "{document}");
    assert_eq!(row(&document, "spike")["state"], "kept", "{document}");
    let why = reason(&document, "spike");
    assert!(
        why.starts_with("archived 34d ago, but mxv could not check what it holds: "),
        "{why}"
    );
    assert!(setup.record("spike").is_file());
    let (_, listed) = setup.json(&["list", "--archived"]);
    assert_eq!(
        row(&listed, "spike")["expires"]["never"],
        "mxv could not check what it holds"
    );
}

#[test]
fn records_that_a_repair_or_a_person_owns_stay_and_say_so() {
    let setup = Setup::new();
    setup.expired(&[("spike", 34), ("old-api", 40), ("halted", 50)]);
    setup.change("halted", |record| record["state"] = "retired".into());
    // The move of an archive to its dated name was killed, so two records
    // name one archive.
    let half = setup.read_record("old-api");
    let days = i64::try_from(half["time"].as_u64().unwrap() / DAY).unwrap();
    let (year, month, day) = multiverse::phase::calendar::civil_from_days(days);
    let dated = format!("old-api-{year:04}-{month:02}-{day:02}");
    let mut other = half;
    other["name"] = dated.clone().into();
    write(
        &setup.record(&dated),
        &other
            .to_string()
            .replace("/old-api\"", &format!("/{dated}\""))
            .replace("/old-api/", &format!("/{dated}/")),
    );
    write(&setup.record("damaged"), "{ damaged");
    let before = setup.kept();

    let (exit, document) = setup.json(&["clean", "--expire", "--dry-run"]);

    assert_eq!(exit, 0, "{document}");
    assert_eq!(
        row(&document, "spike")["state"],
        "would_delete",
        "{document}"
    );
    for (name, says) in [
        ("old-api", "`mxv repair old-api` finishes the move"),
        (dated.as_str(), "finishes the move"),
        (
            "halted",
            "the archive stopped before it finished; `mxv list --archived --all`",
        ),
        ("damaged", "`mxv list --archived --all` gives the next step"),
    ] {
        assert_eq!(row(&document, name)["state"], "kept", "{document}");
        assert!(reason(&document, name).contains(says), "{document}");
    }
    let (exit, document) = setup.json(&["clean", "--expire", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert!(!setup.record("spike").exists());
    let after = setup.kept();
    for name in ["old-api", dated.as_str(), "halted", "damaged"] {
        let path = setup.record(name);
        assert_eq!(after.0.get(&path), before.0.get(&path), "{name}");
    }
}

#[test]
fn one_archive_that_fails_leaves_the_others_to_be_deleted_and_exits_1() {
    let setup = Setup::new();
    setup.expired(&[("spike", 34), ("billing", 41), ("plain", 35)]);
    let id = setup.ran_containers("spike");
    let silent = setup.ran_containers("billing");
    let volume = setup.docker(&id, &silent);

    let (exit, document) = setup.json(&["clean", "--expire", "--yes"]);

    assert_eq!(exit, 1, "{document}");
    assert_eq!(names(&document), ["plain", "spike"], "{document}");
    assert_eq!(document["failures"].as_array().unwrap().len(), 1);
    // The next step looks first and leaves the deletion to a person.
    let failure = &document["failures"][0];
    assert_eq!(
        failure["recovery"]["then"]["call"], "mxv clean --expire --dry-run",
        "{failure}"
    );
    assert_eq!(setup.archived(), ["billing"]);
    let calls = setup.docker_calls();
    let deletes = |call: &str| call.starts_with("volume rm") && call.ends_with(&volume);
    assert!(calls.lines().any(deletes), "{calls}");
}

#[test]
fn clean_all_names_the_archives_that_are_past_retain_and_reclaim_does_not() {
    let setup = Setup::new();
    setup.expired(&[("spike", 34), ("billing", 41), ("young", 2)]);
    // One that never expires is not counted.
    let checkout = setup.created("reports", &[]);
    git(
        &checkout,
        &["commit", "--quiet", "--allow-empty", "-m", "Mine"],
    );
    setup.put_away("reports");
    setup.age("reports", 400);
    let line = "2 archives are older than retain (30d); mxv clean --expire --dry-run lists them";

    let (_, planned) = setup.text(&["clean", "--all", "--dry-run"]);
    let (_, cleaned) = setup.text(&["clean", "--all", "--yes"]);
    let (_, named) = setup.text(&["clean", "next", "--dry-run"]);
    let (_, reclaimed) = setup.text(&["reclaim", "--need", "disk=1TiB", "--dry-run"]);

    assert!(planned.lines().any(|found| found == line), "{planned}");
    assert!(cleaned.lines().any(|found| found == line), "{cleaned}");
    assert!(!named.contains("retain"), "{named}");
    assert!(!reclaimed.contains("retain"), "{reclaimed}");
}

#[test]
fn retain_sets_the_age_and_zero_turns_the_expiry_off() {
    let setup = Setup::new();
    setup.expired(&[("spike", 34)]);
    setup.config("retain = \"35d\"\n");
    let (exit, printed) = setup.text(&["clean", "--expire", "--yes"]);
    assert_eq!(exit, 0, "{printed}");
    assert!(
        printed.contains("No archive is older than retain (35d)."),
        "{printed}"
    );
    setup.config("retain = \"0\"\n");
    let (exit, printed) = setup.text(&["clean", "--expire", "--yes"]);
    assert_eq!(exit, 0, "{printed}");
    assert!(
        printed.contains("retain is \"0\" in the config file, so no archive expires."),
        "{printed}"
    );
    let (_, cleaned) = setup.text(&["clean", "--all", "--dry-run"]);
    assert!(!cleaned.contains("retain"), "{cleaned}");
    let (_, listed) = setup.json(&["list", "--archived"]);
    assert_eq!(
        row(&listed, "spike")["expires"]["never"],
        "retain is \"0\"",
        "{listed}"
    );
    assert_eq!(setup.archived(), ["spike"]);

    setup.config("retain = \"10d\"\n");
    let (exit, document) = setup.json(&["clean", "--expire", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(row(&document, "spike")["state"], "deleted", "{document}");
}

#[test]
fn list_archived_shows_when_each_archive_expires_and_list_does_not() {
    let setup = Setup::new();
    setup.expired(&[("spike", 34)]);
    let time = setup.read_record("spike")["time"].as_u64().unwrap() + 30 * DAY;
    let days = i64::try_from(time / DAY).unwrap();
    let (year, month, day) = multiverse::phase::calendar::civil_from_days(days);
    let date = format!("{year:04}-{month:02}-{day:02}");

    let (exit, printed) = setup.text(&["list", "--archived"]);

    assert_eq!(exit, 0, "{printed}");
    assert!(printed.contains("EXPIRES"), "{printed}");
    assert!(printed.contains(&date), "{printed}");
    let (_, live) = setup.text(&["list"]);
    assert!(!live.contains("EXPIRES"), "{live}");
}

#[test]
fn the_dry_run_and_yes_name_everything_that_goes_with_each_archive() {
    let setup = Setup::new();
    setup.expired(&[("spike", 34), ("billing", 41)]);
    let (services, secrets) = setup.data_and_secrets("spike");
    // This archive has nothing of its own to name, and still gets its line.
    setup.change("billing", |record| {
        record["ignored"] = serde_json::json!([])
    });
    let whole = format!(
        "billing: archived 41d ago, longer than retain (30d)\nspike: archived 34d ago, longer than retain (30d)\n  service data, such as its local databases\n  ignored file \"app/.env\"\n{WITH_EACH}\n"
    );

    let (_, printed) = setup.text(&["clean", "--expire", "--dry-run"]);
    assert!(printed.contains(&whole), "{printed}");
    assert!(!printed.contains("secrets that"), "{printed}");
    let (exit, document) = setup.json(&["clean", "--expire", "--dry-run"]);
    assert_eq!(exit, 0, "{document}");
    let spike = row(&document, "spike");
    assert_eq!(spike["services"], services.display().to_string(), "{spike}");
    assert_eq!(spike["secrets"], 0, "a dry run reads no Keychain: {spike}");
    assert_eq!(row(&document, "billing")["services"], Value::Null);
    assert!(secrets.join("web/API_TOKEN").is_file());

    let (exit, printed) = setup.text(&["clean", "--expire", "--yes"]);
    assert_eq!(exit, 0, "{printed}");
    assert!(printed.contains(&whole), "{printed}");
    assert!(printed.contains("mxv deleted 2 secrets"), "{printed}");
    assert!(!secrets.exists());
}

#[test]
fn the_row_of_a_deleted_archive_counts_its_secrets_and_names_its_service_data() {
    let setup = Setup::new();
    setup.expired(&[("spike", 34), ("billing", 41)]);
    let (services, _) = setup.data_and_secrets("spike");

    let (exit, document) = setup.json(&["clean", "--expire", "--yes"]);

    assert_eq!(exit, 0, "{document}");
    let spike = row(&document, "spike");
    assert_eq!(spike["state"], "deleted");
    assert_eq!(spike["secrets"], 2, "{spike}");
    assert_eq!(spike["services"], services.display().to_string(), "{spike}");
    assert_eq!(row(&document, "billing")["secrets"], 0, "{document}");
    assert_eq!(row(&document, "billing")["services"], Value::Null);
    assert!(!document.to_string().contains("a-token"), "{document}");
}

#[test]
fn an_archive_that_a_restore_took_during_the_question_is_not_called_deleted() {
    let setup = Setup::new();
    setup.expired(&[("spike", 34)]);
    let (services, secrets) = setup.data_and_secrets("spike");

    let (_, rest) = setup.answered_after("y", &["clean", "--expire"], &[], || {
        let (exit, document) = setup.json(&["restore", "spike", "--yes"]);
        assert_eq!(exit, 0, "{document}");
    });

    assert!(
        rest.contains("it was no longer there, so this run deleted nothing"),
        "{rest}"
    );
    assert!(rest.contains("kept"), "{rest}");
    assert!(rest.contains("mxv freed 0 B."), "{rest}");
    for word in ["deleting", "app/.env", "docker volume", "secrets"] {
        assert!(!rest.contains(word), "{word}: {rest}");
    }
    assert!(setup.live().contains(&"spike".to_owned()));
    assert!(services.join("postgres/PG_VERSION").is_file());
    assert!(secrets.join("web/API_TOKEN").is_file());
    assert!(setup.checkout("spike").join(".env").is_file());
}

#[test]
fn a_bad_config_file_leaves_the_archives_listed_without_their_expiry() {
    let setup = Setup::new();
    setup.expired(&[("spike", 34)]);
    for (bad, line) in [
        ("retain = [\n", None),
        (
            "clean_idle = \"7d\"\nretain = \"30\"\n",
            Some("`retain` is refused"),
        ),
        ("unknown = 1\n", Some("unknown")),
    ] {
        setup.config(bad);

        let (exit, printed) = setup.text(&["list", "--archived"]);
        assert_eq!(exit, 0, "{printed}");
        assert!(printed.contains("spike"), "{printed}");
        assert!(printed.contains("config.toml"), "{printed}");
        assert!(line.is_none_or(|line| printed.contains(line)), "{printed}");
        let (exit, document) = setup.json(&["list", "--archived"]);
        assert_eq!(exit, 0, "{document}");
        assert_eq!(row(&document, "spike")["expires"], Value::Null);
        // The expiry itself needs the setting, so it still fails.
        let (exit, document) = setup.json(&["clean", "--expire", "--yes"]);
        assert_eq!(exit, 1, "{document}");
        assert_eq!(document["code"], "mxv::config::invalid", "{document}");
        assert!(setup.record("spike").is_file());
    }
}

#[test]
fn clean_expire_takes_no_other_selection_with_and_without_a_name() {
    let setup = Setup::new();
    setup.expired(&[("spike", 34)]);
    let unnamed: &[&str] = &[];
    for name in [unnamed, &["spike"]] {
        for other in [
            &["--all"][..],
            &["--over-limit"],
            &["--idle", "0s"],
            &["--disposable"],
        ] {
            let mut args = vec!["clean", "--expire", "--yes"];
            args.extend(name);
            args.extend(other);
            let (exit, printed) = setup.text(&args);
            assert_eq!(exit, 2, "{args:?}: {printed}");
        }
    }
    assert_eq!(setup.archived(), ["spike"]);
}

#[test]
fn a_new_archive_that_took_an_agreed_name_stays() {
    let setup = Setup::new();
    setup.expired(&[("spike", 34)]);
    let agreed = setup.read_record("spike")["id"].clone();
    let checkout = setup.created("spike", &[]);
    write(&checkout.join("only-here.md"), "work");
    git(&checkout, &["add", "."]);
    git(&checkout, &["commit", "--quiet", "-m", "Only here"]);
    let commit = git(&checkout, &["rev-parse", "HEAD"]).trim().to_owned();
    let (_, seen) = setup.json(&["clean", "--expire", "--dry-run"]);
    assert_eq!(row(&seen, "spike")["state"], "would_delete", "{seen}");
    // Another session archives the live workspace, which moves the old archive
    // to a dated name.
    setup.put_away("spike");
    assert_ne!(setup.read_record("spike")["id"], agreed);
    let before = setup.kept();

    let (exit, document) = setup.json(&["clean", "--expire", "spike", "--yes"]);

    assert_eq!(exit, 0, "{document}");
    assert_eq!(names(&document), ["spike"]);
    assert_eq!(row(&document, "spike")["state"], "kept", "{document}");
    let why = reason(&document, "spike");
    assert!(why.ends_with(" ago, not longer than retain (30d)"), "{why}");
    assert_eq!(setup.kept(), before);
    assert!(setup.pins().contains(&commit), "{}", setup.pins());

    // Its work keeps it at any age.
    setup.age("spike", 40);
    let (exit, document) = setup.json(&["clean", "--expire", "spike", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    let why = reason(&document, "spike");
    assert!(
        why.starts_with("archived 40d ago, but it holds 1 commit "),
        "{why}"
    );
    assert!(setup.pins().contains(&commit), "{}", setup.pins());
}

#[test]
fn an_expired_archive_that_is_not_named_stays() {
    let setup = Setup::new();
    setup.expired(&[("spike", 34), ("billing", 41), ("docs", 50)]);
    // An unreadable record that nobody named stays out of the output. It is
    // an archive's, so it keeps no other archive from expiring.
    write(&setup.record("damaged"), "{ damaged");

    let (exit, document) = setup.json(&["clean", "--expire", "spike", "--dry-run"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(names(&document), ["spike"]);
    let (_, printed) = setup.text(&["clean", "--expire", "spike", "--dry-run"]);
    for other in ["billing", "docs", "damaged"] {
        assert!(!printed.contains(other), "{other}: {printed}");
    }

    let (question, _) = setup.answered("y", &["clean", "--expire", "spike"], &[]);
    assert!(question.contains("  spike, archived 34 days ago"));
    assert!(question.contains("Delete 1 archive? [y/N]"), "{question}");
    for other in ["billing", "docs", "damaged"] {
        assert!(!question.contains(other), "{other}: {question}");
    }
    assert!(!setup.record("spike").exists());
    assert!(setup.record("billing").is_file());

    let (exit, document) = setup.json(&["clean", "--expire", "billing", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(names(&document), ["billing"]);
    assert_eq!(row(&document, "billing")["state"], "deleted");
    assert!(!setup.record("billing").exists());
    assert!(setup.record("docs").is_file());

    let (exit, document) = setup.json(&["clean", "--expire", "damaged", "--yes"]);
    assert_eq!(exit, 0, "{document}");
    assert_eq!(row(&document, "damaged")["state"], "kept", "{document}");
    assert!(
        reason(&document, "damaged").contains("`mxv list --archived --all` gives the next step"),
        "{document}"
    );
}

#[test]
fn a_name_is_no_way_round_a_check() {
    let setup = Setup::new();
    let checkout = setup.created("edited", &[]);
    write(&checkout.join("draft.md"), "a draft");
    setup.put_away("edited");
    setup.expired(&[("young", 29), ("ahead", 0), ("halted", 3)]);
    setup.age("edited", 52);
    setup.change("ahead", |record| record["time"] = (now() + DAY).into());
    setup.change("halted", |record| record["state"] = "retired".into());
    let before = setup.kept();

    for last in ["--dry-run", "--yes"] {
        let args = [
            "clean", "--expire", "young", "edited", "ahead", "halted", last,
        ];
        let (exit, document) = setup.json(&args);
        assert_eq!(exit, 0, "{document}");
        assert_eq!(names(&document), ["young", "edited", "ahead", "halted"]);
        for (name, why) in [
            ("young", "archived 29d ago, not longer than retain (30d)"),
            (
                "edited",
                "archived 52d ago, but it holds uncommitted work that exists only on this machine; do not delete it unless you no longer need that work",
            ),
            (
                "ahead",
                "its time lies ahead of this machine's clock, so mxv cannot tell how old it is",
            ),
            (
                "halted",
                "archived 3d ago, but the archive stopped before it finished; `mxv list --archived --all` gives the next step",
            ),
        ] {
            assert_eq!(row(&document, name)["state"], "kept", "{document}");
            assert_eq!(reason(&document, name), why);
        }
    }
    assert_eq!(setup.kept(), before);
}

#[test]
fn a_name_that_no_archive_has_fails_alone_and_a_name_twice_counts_once() {
    let setup = Setup::new();
    setup.expired(&[("spike", 34)]);
    // `next` is a live workspace without an archive.
    let args = [
        "clean", "--expire", "nothing", "spike", "next", "spike", "--yes",
    ];

    let (exit, document) = setup.json(&args);

    assert_eq!(exit, 1, "{document}");
    assert_eq!(names(&document), ["spike"]);
    assert_eq!(row(&document, "spike")["state"], "deleted");
    let failures = document["failures"].as_array().unwrap();
    assert_eq!(failures.len(), 2, "{document}");
    for (failure, name) in failures.iter().zip(["nothing", "next"]) {
        assert_eq!(failure["key"], name, "{document}");
        assert_eq!(failure["code"], "mxv::restore::not_found", "{document}");
        assert_eq!(failure["message"], format!("no archive is named {name}"));
        let step = failure["recovery"]["call"].as_str().unwrap();
        assert!(step.starts_with("mxv list --archived"), "{document}");
    }
    assert!(setup.checkout("next").is_dir());
    assert!(setup.live().contains(&"next".to_owned()));
}

#[test]
fn with_retain_off_a_named_archive_stays_and_its_row_says_why() {
    let setup = Setup::new();
    setup.expired(&[("spike", 34)]);
    setup.config("retain = \"0\"\n");

    let (exit, document) = setup.json(&["clean", "--expire", "spike", "nothing", "--yes"]);

    assert_eq!(exit, 1, "{document}");
    assert_eq!(row(&document, "spike")["state"], "kept", "{document}");
    assert_eq!(
        reason(&document, "spike"),
        "archived 34d ago, but retain is \"0\" in the config file, so no archive expires"
    );
    assert_eq!(document["failures"][0]["key"], "nothing", "{document}");
    assert_eq!(setup.archived(), ["spike"]);
}

#[test]
fn the_question_of_the_expiry_holds_only_while_the_archive_is_the_same() {
    let setup = Setup::new();
    setup.expired(&[("spike", 34)]);
    let id = setup.ran_containers("spike");
    let volume = setup.docker(&id, "nobody");
    // The stand-in for docker changes the archive while the run plans, as a
    // restore and a new archive during the question would.
    let docker = setup.root().join("bin/docker");
    let script = fs::read_to_string(&docker).unwrap();
    let record = setup.record("spike");
    let changed = setup.root().join("changed.json");
    let mut other = setup.read_record("spike");
    other["id"] = "0123456789abcdef0123456789abcdef".into();
    let text = other.to_string().replace(
        setup.read_record("spike")["id"].as_str().unwrap(),
        "0123456789abcdef0123456789abcdef",
    );
    write(&changed, &text);
    write(
        &docker,
        &script.replacen(
            "#!/bin/sh\n",
            &format!(
                "#!/bin/sh\nPATH={PATH}\ncp '{}' '{}'\n",
                changed.display(),
                record.display()
            ),
            1,
        ),
    );

    let (exit, document) = setup.json(&["clean", "--expire", "--yes"]);

    assert_eq!(exit, 1, "{document}");
    assert_eq!(
        document["failures"][0]["code"], "mxv::archive::changed",
        "{document}"
    );
    assert_eq!(fs::read_to_string(&record).unwrap(), text);
    assert!(
        !setup.docker_calls().contains("volume rm"),
        "{volume}: {}",
        setup.docker_calls()
    );
}
