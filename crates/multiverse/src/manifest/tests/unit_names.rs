//! Which failure a manifest reports whose unit names phase cannot run, and
//! what the names of the units it joins may be.

use std::path::Path;

use super::{parse, problem};
use crate::manifest::{Joined, Manifest, ManifestProblem};

const PATH: &str = "/repo/mxv.toml";

fn unit_name(name: &str) -> ManifestProblem {
    ManifestProblem::UnitName {
        name: name.to_owned(),
    }
}

fn message(text: &str) -> String {
    let (_, problem) = problem(text);
    let ManifestProblem::Invalid { message } = problem else {
        panic!("{problem:?}");
    };
    message
}

#[test]
fn the_first_unit_in_name_order_whose_name_phase_cannot_run_is_refused_with_its_line() {
    let text = "[processes.web]\nargv = [\"true\"]\n[processes.Worker]\nargv = [\"true\"]\n[containers.Db]\nimage = \"redis:7\"\n";
    assert_eq!(problem(text), (Some(5), unit_name("Db")));
}

#[test]
fn a_unit_that_depends_on_one_with_an_upper_case_name_reports_that_name() {
    let text = "[processes.web]\nargv = [\"true\"]\ndepends_on = [\"Api\"]\npermissions = { connect = [\"Api\"] }\n[processes.Api]\nargv = [\"true\"]\n";
    assert_eq!(problem(text), (Some(5), unit_name("Api")));
}

#[test]
fn two_units_whose_names_differ_in_case_alone_are_two_units_and_no_cycle() {
    let text = "[processes.web]\nargv = [\"true\"]\n[processes.Web]\nargv = [\"true\"]\ndepends_on = [\"web\"]\n";
    assert_eq!(problem(text), (Some(3), unit_name("Web")));
}

#[test]
fn every_other_fault_of_a_file_is_reported_before_an_upper_case_unit_name() {
    let upper = "[processes.Web]\nargv = [\"true\"]\n";
    for (rest, expected) in [
        (
            "[containers.db]\nimage = \"redis:7\"\nvolumes = { \"a.b\" = \"/data\" }\n",
            "volume",
        ),
        ("[tasks.test]\nargv = []\n", "argv"),
        (
            "[processes.a]\nargv = [\"true\"]\ndepends_on = [\"b\"]\n[processes.b]\nargv = [\"true\"]\ndepends_on = [\"a\"]\n",
            "cycle",
        ),
    ] {
        let found = message(&format!("{upper}{rest}"));
        assert!(found.contains(expected), "{expected}: {found}");
    }
}

#[test]
fn a_cycle_of_units_with_upper_case_names_is_reported_as_a_cycle_at_the_first_in_name_order() {
    let text = "[processes.api]\nargv = [\"true\"]\ndepends_on = [\"WEB\"]\n[processes.WEB]\nargv = [\"true\"]\ndepends_on = [\"api\"]\n";
    let (line, _) = problem(text);
    assert_eq!(line, Some(4));
    let found = message(text);
    assert!(
        found.contains("WEB") && found.contains("dependency cycle"),
        "{found}"
    );
}

#[test]
fn a_manifest_that_depends_on_a_joined_unit_whose_name_is_too_long_still_parses() {
    let long = format!("{}-api", "a".repeat(61));
    let joined = Joined {
        units: vec![long.clone(), "b-api".to_owned()],
        ..Joined::default()
    };
    let text = format!(
        "[processes.web]\nargv = [\"true\"]\ndepends_on = [\"{long}\", \"b-api\"]\npermissions = {{ connect = [\"{long}\"] }}\n"
    );
    let manifest = Manifest::parse_joining(&text, Path::new(PATH), &joined).unwrap();
    assert!(manifest.processes.contains_key("web"));
}

#[test]
fn the_wrong_kinds_of_value_where_a_unit_name_belongs_fail_with_their_line() {
    for value in [
        "1",
        "1.5",
        "true",
        "2026-12-24",
        "[\"api\"]",
        "{ name = \"api\" }",
    ] {
        for key in [
            format!("depends_on = [{value}]"),
            format!("permissions = {{ connect = [{value}] }}"),
        ] {
            let text = format!(
                "[processes.api]\nargv = [\"true\"]\n[processes.web]\nargv = [\"true\"]\n{key}\n"
            );
            let (line, problem) = problem(&text);
            assert_eq!(line, Some(5), "{key}: {problem:?}");
        }
    }
    let quoted =
        "[processes.\"2026-12-24\"]\nargv = [\"true\"]\n[processes.1]\nargv = [\"true\"]\n";
    let manifest = parse(quoted).unwrap();
    assert!(manifest.unit("2026-12-24").is_some() && manifest.unit("1").is_some());
}
