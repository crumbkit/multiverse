//! The checks that multiverse's standards.toml adopts the Rust standards
//! and the rules of crumbkit's standard for each crumbkit crate multiverse
//! uses, that scripts/compliance-results.sh gives each rule that a CI job
//! checks that job's result, and that the `multiverse` job runs the skill
//! check that KIT-SKILL-1 names.

#![cfg(test)]
#![expect(
    clippy::disallowed_methods,
    reason = "the tests read the repository's declarations, as trew does, and run cargo and the script as CI does"
)]

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// The rules of crumbkit's standard that a CI job judges, each with the job
/// whose result it takes, in the order the script prints them. The shared
/// lane's clippy and tests judge every rule but KIT-SKILL-1, whose check is
/// the `skill check` step of the `multiverse` job. KIT-1 and KIT-3 are
/// judged by a review in standards.toml instead.
const JOB_RULES: [(&str, &str); 9] = [
    ("KIT-2", "lane"),
    ("KIT-4", "lane"),
    ("KIT-5", "lane"),
    ("KIT-6", "lane"),
    ("KIT-7", "lane"),
    ("KIT-DUR-1", "lane"),
    ("KIT-DUR-2", "lane"),
    ("KIT-PROC-1", "lane"),
    ("KIT-SKILL-1", "multiverse"),
];

/// Each profile of crumbkit 0.6.5 with the prefix of its rule ids. The
/// `crumbkit` profile's ids are `KIT-<number>`, so it comes last.
const PROFILES: [(&str, &str); 4] = [
    ("crumbkit-durable", "KIT-DUR-"),
    ("crumbkit-process", "KIT-PROC-"),
    ("crumbkit-skills", "KIT-SKILL-"),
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
        .unwrap_or_else(|| panic!("{rule} belongs to no profile of crumbkit 0.6.5"))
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
    assert_eq!(string(&standards, "schema"), "trew/standards/v1");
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
        ]
    );
    let map = table("crumbkit-standards.toml");
    assert_eq!(string(&map, "schema"), "crumbkit/adoption/v1");
    let version = map_standards(&map);
    assert_eq!(string(version, "version"), "0.6.5");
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
/// crumbkit-test, and a crate with no profile such as crumbkit-usage, need
/// none.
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
/// directly, of any kind, with the version Cargo.lock holds for it.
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
            let versions: Vec<&str> = packages
                .iter()
                .filter(|package| string(package, "name") == name)
                .map(|package| string(package, "version"))
                .collect();
            assert_eq!(
                versions.len(),
                1,
                "Cargo.lock holds one {name}: {versions:?}"
            );
            let version = versions.first().map(|version| (*version).to_owned());
            (name, version.unwrap_or_default())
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

#[test]
fn the_multiverse_job_runs_the_skill_check_that_kit_skill_1_names() {
    let ci = text(".github/workflows/ci.yml");
    let job = ci
        .split_once("\n  multiverse:\n")
        .and_then(|(_, rest)| rest.split("\n\n  # ").next())
        .expect("ci.yml has a `multiverse` job");
    assert!(
        job.contains("run: cargo crumbkit tool-skill check --bin mxv"),
        "KIT-SKILL-1: the `multiverse` job of ci.yml runs `cargo crumbkit tool-skill check --bin mxv`"
    );
}

/// Runs scripts/compliance-results.sh with `args`.
fn script(args: &[&str]) -> Output {
    Command::new("sh")
        .arg(root().join("scripts/compliance-results.sh"))
        .args(args)
        .env_clear()
        .output()
        .expect("sh starts")
}

/// Returns the results document that the script prints for `args`.
fn results(args: &[&str]) -> serde_json::Value {
    let output = script(args);
    assert!(output.status.success(), "{output:?}");
    serde_json::from_slice(&output.stdout).expect("the script prints JSON")
}

/// Returns the entries of `document`, one for each rule.
fn entries(document: &serde_json::Value) -> Vec<serde_json::Value> {
    assert_eq!(document["schema"], "trew/results/v1");
    document["rules"].as_array().expect("a rules array").clone()
}

/// Returns the entry of `rule` in `entries`.
fn entry<'a>(entries: &'a [serde_json::Value], rule: &str) -> &'a serde_json::Value {
    let id = format!("crumbkit/{rule}");
    entries
        .iter()
        .find(|entry| entry["id"] == id.as_str())
        .unwrap_or_else(|| panic!("the results name {id}: {entries:?}"))
}

#[test]
fn the_script_gives_each_rule_its_jobs_result() {
    for (lane, multiverse) in [("success", "failure"), ("failure", "success")] {
        let document = results(&[&format!("lane={lane}"), &format!("multiverse={multiverse}")]);
        let entries = entries(&document);
        let ids: Vec<String> = entries
            .iter()
            .map(|entry| entry["id"].as_str().expect("an id").to_owned())
            .collect();
        let expected_ids: Vec<String> = JOB_RULES
            .iter()
            .map(|(rule, _)| format!("crumbkit/{rule}"))
            .collect();
        assert_eq!(ids, expected_ids);
        for (rule, job) in JOB_RULES {
            let given = if job == "lane" { lane } else { multiverse };
            let expected = if given == "success" { "pass" } else { "fail" };
            assert_eq!(entry(&entries, rule)["result"], expected, "{rule}");
        }
    }
}

#[test]
fn the_script_marks_each_rule_not_run_when_its_job_did_not_finish() {
    for unfinished in ["lane", "multiverse"] {
        for result in ["skipped", "cancelled"] {
            let given = |job: &str| if job == unfinished { result } else { "success" };
            let document = results(&[
                &format!("lane={}", given("lane")),
                &format!("multiverse={}", given("multiverse")),
            ]);
            let entries = entries(&document);
            for (rule, job) in JOB_RULES {
                let entry = entry(&entries, rule);
                if job == unfinished {
                    assert_eq!(entry["result"], "not_run", "{unfinished}={result}: {entry}");
                    assert_eq!(
                        entry["code"],
                        format!("multiverse::lanes::{result}"),
                        "{unfinished}={result}: {entry}"
                    );
                } else {
                    assert_eq!(entry["result"], "pass", "{unfinished}={result}: {entry}");
                }
            }
        }
    }
}

#[test]
fn the_script_refuses_a_missing_repeated_or_unknown_job_and_admits_each_job_once() {
    for args in [
        &[][..],
        &["lane=success"][..],
        &["multiverse=success"][..],
        &["lane=success", "lane=success", "multiverse=success"][..],
        &["lane=success", "multiverse=success", "advisories=success"][..],
        &["lane=done", "multiverse=success"][..],
        &["lane=success", "multiverse=done"][..],
    ] {
        let output = script(args);
        assert_eq!(output.status.code(), Some(2), "{args:?}: {output:?}");
        assert!(output.stdout.is_empty(), "{args:?}: {output:?}");
        assert!(!output.stderr.is_empty(), "{args:?}: {output:?}");
    }
    for args in [
        &["lane=success", "multiverse=success"][..],
        &["multiverse=skipped", "lane=failure"][..],
    ] {
        let output = script(args);
        assert_eq!(output.status.code(), Some(0), "{args:?}: {output:?}");
    }
}
