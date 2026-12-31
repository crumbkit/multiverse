//! The checks that multiverse's standards.toml adopts the Rust standards
//! and the rules of crumbkit's standard for each crumbkit crate multiverse
//! uses, that its `[[job]]` entries give each rule that a CI job checks and
//! each case of the suite `gates` that job's result, that the `compliance`
//! job passes those jobs' results to trew, and that the `multiverse` job
//! runs the skill check that KIT-SKILL-1 names. They also
//! check the owners of the BASE-21, BASE-24 and BASE-50 bindings of
//! rust-standards.toml against the code, so the `lane` job judges those
//! rules.

#![cfg(test)]
#![expect(
    clippy::disallowed_methods,
    reason = "the tests read the repository's declarations, as trew does, and run cargo as CI does"
)]

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The rules of crumbkit's standard that a CI job judges, each with the job
/// whose result it takes, in the order that its `[[job]]` in standards.toml
/// lists them. The shared
/// lane's clippy and tests judge every rule but KIT-SKILL-1, whose check is
/// the `skill check` step of the `multiverse` job. KIT-1, KIT-3 and
/// KIT-USE-1 are judged by a review in standards.toml instead.
const JOB_RULES: [(&str, &str); 12] = [
    ("KIT-2", "lane"),
    ("KIT-4", "lane"),
    ("KIT-5", "lane"),
    ("KIT-6", "lane"),
    ("KIT-7", "lane"),
    ("KIT-8", "lane"),
    ("KIT-9", "lane"),
    ("KIT-DUR-1", "lane"),
    ("KIT-DUR-2", "lane"),
    ("KIT-PROC-1", "lane"),
    ("KIT-USE-2", "lane"),
    ("KIT-SKILL-1", "multiverse"),
];

/// The rules of the Rust standards that the `lane` job judges, in the
/// order that its `[[job]]` in standards.toml lists them. rust-standards.toml binds each one, and
/// its `checks` name the clippy entries or the tests that the `lane` job
/// runs. BASE-58 is bound too, and `trew report` judges its pin itself.
const RUST_LANE_RULES: [&str; 6] = ["BASE-5", "BASE-21", "BASE-24", "BASE-50", "DUR-1", "DUR-4"];

/// The rules of the Rust standards that standards.toml opts out of.
const RUST_OPT_OUTS: [&str; 1] = ["PROC-1"];

/// The repo-standards rules that multiverse opts out of: trew 0.9.0 reports
/// that it does not meet REPO-7, because it has no DOCS.md yet.
const REPO_OPT_OUTS: [&str; 1] = ["REPO-7"];

/// BASE-21's limit: the most lines a production `.rs` file has.
const LINE_LIMIT: usize = 1_000;

/// The cases of the suite `gates`, in the order of their jobs' `[[job]]`
/// entries in standards.toml. Each
/// is the job of ci.yml with that name, and together they are the checks
/// that the ruleset of main requires and that run on main. The ruleset also
/// requires `sandbox-changes` and `file-size`, which read a pull request's
/// changes and run on no other event. `lane` and `multiverse` also judge
/// `JOB_RULES`.
const GATES: [&str; 3] = ["lane", "multiverse", "postgres-18"];

/// Each profile of crumbkit 0.10.0 with the prefix of its rule ids. The
/// `crumbkit` profile's ids are `KIT-<number>`, so it comes last.
const PROFILES: [(&str, &str); 5] = [
    ("crumbkit-durable", "KIT-DUR-"),
    ("crumbkit-process", "KIT-PROC-"),
    ("crumbkit-skills", "KIT-SKILL-"),
    ("crumbkit-usage", "KIT-USE-"),
    ("crumbkit", "KIT-"),
];

/// The repository's root.
fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Returns the text of the file `name` under the repository root.
fn text(name: &str) -> String {
    std::fs::read_to_string(root().join(name))
        .unwrap_or_else(|error| panic!("{name} is in the repository: {error}"))
}

/// Returns the table that the file `name` under the repository root holds.
fn table(name: &str) -> toml::Table {
    text(name)
        .parse()
        .unwrap_or_else(|error| panic!("{name} is valid TOML: {error}"))
}

/// Returns the strings of the array that `table` holds under `key`.
fn strings(table: &toml::Table, key: &str) -> BTreeSet<String> {
    table
        .get(key)
        .and_then(toml::Value::as_array)
        .map(|values| {
            values
                .iter()
                .filter_map(|value| value.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

/// Returns the tables of the array of tables `key` in `table`.
fn tables<'a>(table: &'a toml::Table, key: &str) -> Vec<&'a toml::Table> {
    table
        .get(key)
        .and_then(toml::Value::as_array)
        .map(|values| values.iter().filter_map(toml::Value::as_table).collect())
        .unwrap_or_default()
}

/// Returns the string that `table` holds under `key`.
fn string<'a>(table: &'a toml::Table, key: &str) -> &'a str {
    table
        .get(key)
        .and_then(toml::Value::as_str)
        .unwrap_or_else(|| panic!("the table gives no string `{key}`: {table:?}"))
}

/// Returns the `standards` table of crumbkit-standards.toml.
fn map_standards(map: &toml::Table) -> &toml::Table {
    map.get("standards")
        .and_then(toml::Value::as_table)
        .expect("the map names its standards")
}

/// Returns the profile whose rules `rule` belongs to.
fn profile_of(rule: &str) -> &'static str {
    PROFILES
        .iter()
        .find(|(_, prefix)| {
            rule.strip_prefix(prefix)
                .is_some_and(|rest| rest.chars().all(|c| c.is_ascii_digit()))
        })
        .map(|(profile, _)| *profile)
        .unwrap_or_else(|| panic!("{rule} belongs to no profile of crumbkit 0.10.0"))
}

/// Returns the ids of the rules that the index standards/crumbkit.toml
/// lists for the profiles that crumbkit-standards.toml adopts.
fn adopted_rules() -> BTreeSet<String> {
    let profiles = strings(&table("crumbkit-standards.toml"), "profiles");
    let index = table("standards/crumbkit.toml");
    let rules = index
        .get("rules")
        .and_then(toml::Value::as_table)
        .expect("the index lists its rules under [rules]");
    rules
        .keys()
        .filter(|rule| profiles.contains(profile_of(rule)))
        .cloned()
        .collect()
}

/// Returns the full names of the rules that a `[[review]]` of
/// standards.toml judges.
fn reviewed_rules() -> BTreeSet<String> {
    tables(&table("standards.toml"), "review")
        .into_iter()
        .map(|review| string(review, "rule").to_owned())
        .collect()
}

#[test]
fn standards_toml_adopts_the_rust_standards_and_crumbkits_standard_with_their_indexes() {
    let standards = table("standards.toml");
    assert_eq!(string(&standards, "schema"), "trew/standards/v3");
    assert_eq!(string(&standards, "repository"), "crumbkit/multiverse");
    let adopted: Vec<(&str, &str)> = tables(&standards, "adopt")
        .into_iter()
        .map(|adopt| (string(adopt, "file"), string(adopt, "index")))
        .collect();
    assert_eq!(
        adopted,
        [
            ("rust-standards.toml", "standards/rust-standards.toml"),
            ("crumbkit-standards.toml", "standards/crumbkit.toml"),
            ("repo-standards.toml", "standards/repo-standards.toml"),
        ]
    );
    // Each index has the schema that trew's scripts/write-index gave it when
    // it was last written. Both schemas name each rule's profile.
    for (index, schema) in [
        ("standards/rust-standards.toml", "trew/index/v3"),
        ("standards/crumbkit.toml", "trew/index/v5"),
        ("standards/repo-standards.toml", "trew/index/v5"),
    ] {
        assert_eq!(string(&table(index), "schema"), schema, "{index}");
    }
    let map = table("crumbkit-standards.toml");
    assert_eq!(string(&map, "schema"), "crumbkit/adoption/v1");
    let version = map_standards(&map);
    assert_eq!(string(version, "version"), "0.10.0");
    assert_eq!(
        string(version, "commit"),
        string(&table("standards/crumbkit.toml"), "commit"),
        "the map and the index name the same crumbkit commit"
    );
}

#[test]
fn crumbkit_standards_toml_binds_each_rule_of_each_adopted_profile_once() {
    let map = table("crumbkit-standards.toml");
    let bound: Vec<String> = tables(&map, "binding")
        .into_iter()
        .map(|binding| string(binding, "rule").to_owned())
        .collect();
    let unique: BTreeSet<String> = bound.iter().cloned().collect();
    assert_eq!(
        bound.len(),
        unique.len(),
        "a rule is bound twice: {bound:?}"
    );
    assert_eq!(unique, adopted_rules());
}

/// Returns each crumbkit crate with a profile that a package of the
/// workspace names as a normal or build dependency: the crates whose
/// profiles KIT-7 asks multiverse to adopt. A dev-dependency such as
/// crumbkit-test needs none.
fn profiled_dependencies() -> BTreeSet<String> {
    let output = Command::new(env!("CARGO"))
        .args([
            "metadata",
            "--format-version",
            "1",
            "--no-deps",
            "--offline",
        ])
        .current_dir(root())
        .output()
        .expect("cargo starts");
    assert!(output.status.success(), "{output:?}");
    let metadata: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("cargo metadata prints JSON");
    let packages = metadata["packages"].as_array().expect("a packages array");
    packages
        .iter()
        .flat_map(|package| package["dependencies"].as_array().into_iter().flatten())
        .filter(|dependency| dependency["kind"].is_null() || dependency["kind"] == "build")
        .filter_map(|dependency| dependency["name"].as_str())
        .filter(|name| PROFILES.iter().any(|(profile, _)| profile == name))
        .map(str::to_owned)
        .collect()
}

#[test]
fn crumbkit_standards_toml_adopts_the_profile_of_each_crumbkit_crate_multiverse_uses() {
    assert_eq!(
        strings(&table("crumbkit-standards.toml"), "profiles"),
        profiled_dependencies(),
        "KIT-7: crumbkit-standards.toml's `profiles` names each crumbkit crate with a \
         profile that crates/*/Cargo.toml names as a normal or build dependency"
    );
}

/// Returns the name of each crumbkit crate that the workspace names
/// directly, of any kind, with the version that Cargo.lock gives the
/// workspace's own packages. Cargo.lock may hold an older version beside it
/// for a dependency that still requires one, as deadband does.
fn locked_crumbkit_crates() -> Vec<(String, String)> {
    let lock = table("Cargo.lock");
    let packages = tables(&lock, "package");
    let workspace = table("Cargo.toml");
    let named: BTreeSet<String> = workspace
        .get("workspace")
        .and_then(|workspace| workspace.get("dependencies"))
        .and_then(toml::Value::as_table)
        .expect("Cargo.toml names its workspace dependencies")
        .keys()
        .filter(|name| name.starts_with("crumbkit"))
        .cloned()
        .collect();
    assert!(!named.is_empty(), "the workspace names no crumbkit crate");
    named
        .into_iter()
        .map(|name| {
            let held: Vec<&str> = packages
                .iter()
                .filter(|package| string(package, "name") == name)
                .map(|package| string(package, "version"))
                .collect();
            // A package of the workspace has no `source`. Its dependency is
            // `<name>`, or `<name> <version>` when Cargo.lock holds several
            // versions of it.
            let used: BTreeSet<String> = packages
                .iter()
                .filter(|package| !package.contains_key("source"))
                .flat_map(|package| strings(package, "dependencies"))
                .filter_map(|dependency| {
                    let mut words = dependency.split(' ');
                    (words.next() == Some(name.as_str())).then(|| {
                        words
                            .next()
                            .or_else(|| held.first().copied())
                            .unwrap_or_default()
                            .to_owned()
                    })
                })
                .collect();
            assert_eq!(
                used.len(),
                1,
                "the workspace's packages use one {name}: {used:?} of {held:?}"
            );
            (name, used.into_iter().next().unwrap_or_default())
        })
        .collect()
}

#[test]
fn cargo_lock_holds_the_crumbkit_version_that_crumbkit_standards_toml_names() {
    let map = table("crumbkit-standards.toml");
    let version = string(map_standards(&map), "version");
    for (name, locked) in locked_crumbkit_crates() {
        assert_eq!(
            locked, version,
            "Cargo.lock holds {name} {locked}, and crumbkit-standards.toml adopts crumbkit \
             {version}; move the map, its commit and standards/crumbkit.toml with the crate"
        );
    }
}

/// Checks the package `name` under crates/ against KIT-9. `conventions!`
/// runs the same check on crates/mxv alone, and KIT-9 binds the whole
/// program.
fn check_process_starts_of(name: &str) {
    crumbkit_test::check_process_starts(root().join("crates").join(name));
}

#[test]
fn each_process_that_multiverse_starts_has_a_limit_or_says_why_it_has_none() {
    check_process_starts_of("multiverse");
}

#[test]
fn each_process_that_phase_starts_has_a_limit_or_says_why_it_has_none() {
    check_process_starts_of("phase");
}

#[test]
fn mxv_services_starts_no_process_without_a_limit_or_a_reason() {
    check_process_starts_of("services");
}

#[test]
fn every_index_names_the_same_crumbkit_standards_commit() {
    let standards = table("standards.toml");
    assert_eq!(string(&standards, "set"), "crumbkit/standards");
    let commits: BTreeSet<String> = tables(&standards, "adopt")
        .into_iter()
        .map(|adopt| string(&table(string(adopt, "index")), "groups_commit").to_owned())
        .collect();
    assert_eq!(
        commits.len(),
        1,
        "trew names the standards commit only when every index names the same one: {commits:?}"
    );
}

#[test]
fn the_suite_gates_holds_each_required_job_that_runs_on_main() {
    let standards = table("standards.toml");
    let suites = tables(&standards, "suite");
    let [suite] = suites.as_slice() else {
        panic!("standards.toml declares one suite: {suites:?}");
    };
    assert_eq!(string(suite, "name"), "gates");
    assert_eq!(
        strings(suite, "groups"),
        BTreeSet::from(["testing".to_owned()])
    );
    assert_eq!(strings(suite, "cases"), GATES.map(str::to_owned).into());
}

/// Returns the full names of the rules that a CI job judges.
fn job_rules() -> BTreeSet<String> {
    JOB_RULES
        .iter()
        .map(|(rule, _)| format!("crumbkit/{rule}"))
        .collect()
}

#[test]
fn each_crumbkit_rule_takes_a_jobs_result_or_a_review_and_never_both() {
    let jobs = job_rules();
    let reviewed: BTreeSet<String> = reviewed_rules()
        .into_iter()
        .filter(|rule| rule.starts_with("crumbkit/"))
        .collect();
    assert!(
        jobs.is_disjoint(&reviewed),
        "a rule that a job checks takes the job's result, not a review: {:?}",
        jobs.intersection(&reviewed).collect::<Vec<_>>()
    );
    let judged: BTreeSet<String> = jobs.union(&reviewed).cloned().collect();
    let adopted: BTreeSet<String> = adopted_rules()
        .into_iter()
        .map(|rule| format!("crumbkit/{rule}"))
        .collect();
    assert_eq!(judged, adopted);
}

/// Returns the text of the job `name` of ci.yml, up to the comment that
/// opens the next job.
fn job<'a>(ci: &'a str, name: &str) -> &'a str {
    ci.split_once(&format!("\n  {name}:\n"))
        .and_then(|(_, rest)| rest.split("\n\n  # ").next())
        .unwrap_or_else(|| panic!("ci.yml has a `{name}` job"))
}

#[test]
fn the_multiverse_job_runs_the_skill_check_that_kit_skill_1_names() {
    let ci = text(".github/workflows/ci.yml");
    assert!(
        job(&ci, "multiverse")
            .contains("run: cargo crumbkit tool-skill check --bin mxv --skill crates/mxv/skills"),
        "KIT-SKILL-1: the `multiverse` job of ci.yml runs `cargo crumbkit tool-skill check --bin mxv --skill crates/mxv/skills`"
    );
}

#[test]
fn the_skill_check_installs_the_cargo_crumbkit_that_crumbkit_standards_toml_adopts() {
    let ci = text(".github/workflows/ci.yml");
    let map = table("crumbkit-standards.toml");
    let version = string(map_standards(&map), "version");
    let install = format!("run: cargo install cargo-crumbkit --version {version} --locked");
    assert!(
        job(&ci, "multiverse").contains(&install),
        "the `multiverse` job of ci.yml installs cargo-crumbkit {version}, the release \
         crumbkit-standards.toml adopts: `{install}`"
    );
    assert!(
        text("rust-standards.toml").contains(&format!("installs cargo-crumbkit {version}, ")),
        "the `lanes` decision of rust-standards.toml names cargo-crumbkit {version}"
    );
}

#[test]
fn each_job_that_the_report_takes_a_result_from_runs_in_every_run_and_hides_no_failure() {
    let ci = text(".github/workflows/ci.yml");
    for name in GATES {
        let job = job(&ci, name);
        assert!(
            !job.lines().any(|line| line.starts_with("    if:")),
            "the `{name}` job runs on every event of ci.yml, the schedule included"
        );
        assert!(
            !job.contains("continue-on-error"),
            "the `{name}` job fails when one of its steps fails"
        );
    }
}

#[test]
fn the_macos_job_fails_unless_every_part_of_the_macos_tests_succeeded() {
    let ci = text(".github/workflows/ci.yml");
    let parts = job(&ci, "macos-tests");
    let gate = job(&ci, "macos");
    let partitions: Vec<usize> = parts
        .split_once("        partition: [")
        .and_then(|(_, rest)| rest.split_once(']'))
        .expect("the `macos-tests` job lists its partitions")
        .0
        .split(", ")
        .map(|number| number.parse().expect("a partition is a number"))
        .collect();
    assert_eq!(
        partitions,
        (1..=partitions.len()).collect::<Vec<_>>(),
        "nextest numbers the partitions from 1, and each one runs: {parts}"
    );
    assert!(
        parts.contains(
            "cargo nextest run --locked --workspace --all-features\n          --partition \"hash:$PART/$PARTS\"\n"
        ) && parts.contains("          PART: ${{ matrix.partition }}\n")
            && parts.contains("          PARTS: ${{ strategy.job-total }}\n"),
        "each part runs its own share of every test: {parts}"
    );
    assert!(
        parts.contains("      fail-fast: false\n") && !parts.contains("continue-on-error"),
        "a part that fails stops no other part and hides no failure: {parts}"
    );
    assert!(
        gate.contains("    needs: [sandbox-changes, macos-tests]\n")
            && gate.contains("      always() && (")
            && gate.contains("          RESULT: ${{ needs.macos-tests.result }}\n")
            && gate.contains("run: test \"$RESULT\" = success"),
        "the `macos` job runs after a part failed, was cancelled or was skipped, and then fails: {gate}"
    );
    let events = |job: &str| {
        job.split_once(" && (")
            .and_then(|(_, rest)| rest.split_once("'true')"))
            .map(|(events, _)| events.to_owned())
            .expect("the job's condition lists its events")
    };
    assert_eq!(
        events(parts),
        events(gate),
        "the `macos` job runs on the events that its parts run on"
    );
}

#[test]
fn the_compliance_job_passes_each_jobs_result_to_trew_v0_9_0_on_main() {
    let ci = text(".github/workflows/ci.yml");
    let compliance = job(&ci, "compliance");
    assert!(
        compliance.contains(&format!("    needs: [{}, file-size]\n", GATES.join(", "))),
        "the `compliance` job waits for {GATES:?} and `file-size`: {compliance}"
    );
    assert!(
        compliance.contains(
            "    if: >-\n      !cancelled()\n      && github.event_name != 'pull_request'\n      \
             && github.event_name != 'merge_group'\n      && github.ref == 'refs/heads/main'\n    \
             permissions:\n"
        ),
        "the `compliance` job reports each run on main, whatever its jobs' results: {compliance}"
    );
    assert!(
        compliance.contains(
            "uses: crumbkit/trew/.github/workflows/compliance.yml@16e6aa0a8a2824a3da36bc54a9dad624fff3eac2"
        ),
        "the `compliance` job calls trew's compliance.yml at v0.9.0: {compliance}"
    );
    assert!(
        compliance.contains("    with:\n      needs: ${{ toJSON(needs) }}"),
        "the `compliance` job passes GitHub's `needs` to trew: {compliance}"
    );
}

#[test]
fn each_jobs_entry_judges_the_rules_that_the_job_checks_and_then_its_case() {
    let standards = table("standards.toml");
    let entries: Vec<(&str, Vec<&str>)> = tables(&standards, "job")
        .into_iter()
        .map(|entry| {
            let judges = entry
                .get("judges")
                .and_then(toml::Value::as_array)
                .expect("a `[[job]]` lists what it judges")
                .iter()
                .map(|id| id.as_str().expect("an id is a string"))
                .collect();
            (string(entry, "name"), judges)
        })
        .collect();
    let judged = judged();
    let mut expected: Vec<(&str, Vec<&str>)> = GATES
        .iter()
        .map(|name| {
            let ids = judged
                .iter()
                .filter(|(_, job)| job == name)
                .map(|(id, _)| id.as_str())
                .collect();
            (*name, ids)
        })
        .collect();
    expected.push(("file-size", Vec::new()));
    assert_eq!(
        entries, expected,
        "standards.toml has a `[[job]]` for each job of `compliance`'s `needs`, and each \
         judges the rules that the job checks and then its case of the suite `gates`"
    );
}

/// Returns the id of each rule of crumbkit's standard, then of each rule of
/// the Rust standards, and then of each case of the suite `gates`, with the
/// job whose result it takes.
fn judged() -> Vec<(String, &'static str)> {
    JOB_RULES
        .iter()
        .map(|(rule, job)| (format!("crumbkit/{rule}"), *job))
        .chain(
            RUST_LANE_RULES
                .iter()
                .map(|rule| (format!("rust-standards/{rule}"), "lane")),
        )
        .chain(GATES.iter().map(|case| (format!("gates/{case}"), *case)))
        .collect()
}

#[test]
fn the_standards_job_gates_each_pull_request_with_trew_v0_9_0() {
    let ci = text(".github/workflows/ci.yml");
    let standards = job(&ci, "standards");
    assert!(
        standards.contains("    if: github.event_name == 'pull_request'\n"),
        "the `standards` job runs on pull requests: {standards}"
    );
    assert!(
        standards.contains(
            "uses: crumbkit/trew/.github/workflows/compliance.yml@16e6aa0a8a2824a3da36bc54a9dad624fff3eac2"
        ),
        "the `standards` job calls trew's compliance.yml at v0.9.0: {standards}"
    );
    assert!(
        standards.contains("      gate: true"),
        "the `standards` job fails when a rule fails: {standards}"
    );
}

#[test]
fn repo_standards_toml_binds_the_rules_multiverse_meets_with_no_exception() {
    let map = table("repo-standards.toml");
    assert_eq!(string(&map, "schema"), "repo-standards/adoption/v1");
    let bindings = tables(&map, "binding");
    let [repo_1, repo_2, repo_3, repo_4, repo_10, repo_11] = bindings.as_slice() else {
        panic!("repo-standards.toml binds six rules: {bindings:?}");
    };
    assert_eq!(string(repo_1, "rule"), "REPO-1");
    assert_eq!(
        strings(repo_1, "owners"),
        BTreeSet::from(["AGENTS.md".to_owned()])
    );
    // REPO-2 to REPO-4 judge .github/dependabot.yml.
    for (binding, rule) in [(repo_2, "REPO-2"), (repo_3, "REPO-3"), (repo_4, "REPO-4")] {
        assert_eq!(string(binding, "rule"), rule);
        assert_eq!(
            strings(binding, "owners"),
            BTreeSet::from([".github/dependabot.yml".to_owned()])
        );
    }
    // No workflow here reads a stored secret, so secrets.toml is absent and
    // both secrets rules pass; the first secret that a workflow reads needs
    // its record there.
    assert_eq!(string(repo_10, "rule"), "REPO-10");
    assert!(
        strings(repo_10, "owners").contains("secrets.toml"),
        "REPO-10 is owned by secrets.toml: {repo_10:?}"
    );
    assert_eq!(string(repo_11, "rule"), "REPO-11");
    assert_eq!(
        strings(repo_11, "owners"),
        BTreeSet::from(["secrets.toml".to_owned()])
    );
    assert!(
        tables(&map, "exception").is_empty(),
        "no binding of repo-standards.toml has an exception"
    );
}

/// Returns the binding of `rule` in rust-standards.toml.
fn rust_binding(rule: &str) -> toml::Table {
    let map = table("rust-standards.toml");
    let found: Vec<&toml::Table> = tables(&map, "binding")
        .into_iter()
        .filter(|binding| string(binding, "rule") == rule)
        .collect();
    let [binding] = found.as_slice() else {
        panic!("rust-standards.toml binds {rule} once: {found:?}");
    };
    (*binding).clone()
}

/// Returns each production `.rs` file under crates/, from the repository
/// root, as BASE-21 and scripts/file-size-ratchet count them: every file
/// but tests.rs, a `*_tests.rs` and a file under a tests/, benches/ or
/// fixtures/ directory.
fn production_files() -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    let mut pending = vec![PathBuf::from("crates")];
    while let Some(directory) = pending.pop() {
        let entries = std::fs::read_dir(root().join(&directory))
            .unwrap_or_else(|error| panic!("{} is readable: {error}", directory.display()));
        for entry in entries {
            let entry = entry.expect("a directory entry");
            let name = entry.file_name().to_string_lossy().into_owned();
            let path = directory.join(&name);
            let kind = entry.file_type().expect("an entry's type");
            if kind.is_dir() {
                if !matches!(name.as_str(), "tests" | "benches" | "fixtures" | "target") {
                    pending.push(path);
                }
            } else if kind.is_file()
                && name.ends_with(".rs")
                && name != "tests.rs"
                && !name.ends_with("_tests.rs")
            {
                found.insert(path.to_string_lossy().into_owned());
            }
        }
    }
    found
}

/// Returns the production files whose text satisfies `holds`.
fn production_files_where(holds: impl Fn(&str) -> bool) -> BTreeSet<String> {
    production_files()
        .into_iter()
        .filter(|file| holds(&text(file)))
        .collect()
}

#[test]
fn rust_standards_toml_binds_each_rule_the_lane_job_judges_and_standards_toml_opts_out_of_proc_1_and_repo_7()
 {
    let map = table("rust-standards.toml");
    let bound: Vec<String> = tables(&map, "binding")
        .into_iter()
        .map(|binding| string(binding, "rule").to_owned())
        .collect();
    let unique: BTreeSet<String> = bound.iter().cloned().collect();
    assert_eq!(
        bound.len(),
        unique.len(),
        "a rule is bound twice: {bound:?}"
    );
    let expected: BTreeSet<String> = RUST_LANE_RULES
        .iter()
        .chain(&["BASE-58"])
        .map(|rule| (*rule).to_owned())
        .collect();
    assert_eq!(unique, expected);
    for rule in RUST_LANE_RULES {
        let binding = rust_binding(rule);
        assert!(
            !strings(&binding, "owners").is_empty() && !strings(&binding, "checks").is_empty(),
            "{rule}'s binding names its owners and its checks: {binding:?}"
        );
        assert!(
            !string(&binding, "note").trim().is_empty(),
            "{rule}'s binding has a note: {binding:?}"
        );
    }
    let standards = table("standards.toml");
    let opted: Vec<(String, String)> = tables(&standards, "opt_out")
        .into_iter()
        .map(|opt| {
            (
                string(opt, "rule").to_owned(),
                string(opt, "reason").to_owned(),
            )
        })
        .collect();
    assert_eq!(
        opted
            .iter()
            .map(|(rule, _)| rule.clone())
            .collect::<Vec<_>>(),
        RUST_OPT_OUTS
            .map(|rule| format!("rust-standards/{rule}"))
            .into_iter()
            .chain(REPO_OPT_OUTS.map(|rule| format!("repo-standards/{rule}")))
            .collect::<Vec<_>>(),
    );
    for (rule, reason) in &opted {
        assert!(
            !reason.trim().is_empty() && reason.chars().count() <= 1_000,
            "{rule}'s reason holds 1 to 1,000 characters, as trew requires: {reason}"
        );
    }
    assert!(
        tables(&standards, "not_applicable").is_empty(),
        "every rule of the adopted profiles applies to multiverse"
    );
}

#[test]
fn no_production_file_is_over_the_base_21_limit_and_no_exception_allows_one() {
    let over = production_files_where(|text| text.lines().count() > LINE_LIMIT);
    assert!(
        over.is_empty(),
        "BASE-21: a production file has more than {LINE_LIMIT} lines; split it by \
         responsibility: {over:?}"
    );
    let map = table("rust-standards.toml");
    let excepted = tables(&map, "exception")
        .into_iter()
        .any(|exception| string(exception, "rule") == "BASE-21");
    assert!(
        !excepted,
        "rust-standards.toml has a BASE-21 exception, and no production file may go over \
         the limit; split the file instead"
    );
}

#[test]
fn the_base_24_owners_are_exactly_the_production_files_that_read_a_secret() {
    // A text check: it finds `expose_secret`, `expose_secret_mut` and
    // starmap's `.expose()`, and misses a call through a renamed import.
    let reading =
        production_files_where(|text| text.contains("expose_secret") || text.contains(".expose()"));
    assert_eq!(
        reading,
        strings(&rust_binding("BASE-24"), "owners"),
        "BASE-24: read a secret only in the files that rust-standards.toml's BASE-24 binding lists"
    );
}

/// Reports whether `text` names a lock type of `std::sync` or its
/// poisoning error as a whole word.
fn names_a_lock(text: &str) -> bool {
    text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .any(|word| matches!(word, "Mutex" | "RwLock" | "Condvar" | "PoisonError"))
}

#[test]
fn the_base_50_owners_are_exactly_the_production_files_that_take_a_lock_and_each_recovery_says_why()
{
    let owners = strings(&rust_binding("BASE-50"), "owners");
    assert_eq!(
        production_files_where(names_a_lock),
        owners,
        "BASE-50: take each std::sync lock through the owners that rust-standards.toml's \
         BASE-50 binding lists"
    );
    for owner in &owners {
        let text = text(owner);
        let lines: Vec<&str> = text.lines().collect();
        let recoveries: Vec<usize> = lines
            .iter()
            .enumerate()
            .filter(|(_, line)| line.contains("PoisonError::into_inner"))
            .map(|(at, _)| at)
            .collect();
        assert!(!recoveries.is_empty(), "{owner} recovers its lock");
        for at in recoveries {
            let before = lines.get(at.saturating_sub(8)..at).unwrap_or_default();
            assert!(
                before
                    .iter()
                    .any(|line| line.trim_start().starts_with("// BASE-50: ")),
                "BASE-50: the recovery at {owner}:{} has a `// BASE-50:` comment that says \
                 why the data cannot be half-changed",
                at + 1
            );
        }
    }
}
