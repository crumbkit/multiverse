use std::path::Path;

use phase::{Selection, Target};

use super::{apps, selection, startable};
use crate::manifest::Manifest;
use crate::phase_plan::secrets::{Consumer, SecretFailure, SecretProblem, SecretSource};

fn names(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}

#[test]
fn a_selection_holds_every_unit_it_is_given_and_an_empty_one_is_every_unit() {
    let units = apps(names(&["mxv-postgres", "web"]).iter()).unwrap();
    let target = |app: &str| Target {
        app: app.parse().unwrap(),
        process: None,
    };
    assert_eq!(
        selection(&units),
        Selection::only(vec![target("mxv-postgres"), target("web")])
    );
    assert_eq!(selection(&[]), Selection::All);
}

#[test]
fn a_name_that_is_no_apps_is_returned_and_never_left_out() {
    assert_eq!(
        apps(names(&["web", "Web!", "x y"]).iter()),
        Err("Web!".to_owned())
    );
}

/// The units `api` and `web`, of which `api` needs `db` and `web` needs `cache`,
/// and the units `jobs` and `admin`, which need `db` and `api`.
const MANIFEST: &str = "[processes.db]\nargv = [\"true\"]\n[processes.cache]\nargv = [\"true\"]\n[processes.api]\nargv = [\"true\"]\ndepends_on = [\"db\"]\n[processes.web]\nargv = [\"true\"]\ndepends_on = [\"cache\"]\n[processes.jobs]\nargv = [\"true\"]\ndepends_on = [\"db\"]\n[processes.admin]\nargv = [\"true\"]\ndepends_on = [\"api\"]\n";

/// Returns what a command that names `named` starts while `api` lacks a secret,
/// sorted.
fn starts(named: &[&str]) -> Vec<String> {
    let manifest = Manifest::parse(MANIFEST, Path::new("mxv.toml")).unwrap();
    let source = SecretSource::Generated;
    let lacks = SecretFailure::new(
        Consumer::Unit("api".to_owned()),
        "TOKEN".to_owned(),
        source,
        SecretProblem::NotGranted,
    );
    let named = names(named);
    let order = manifest.start_order(&named).unwrap();
    let mut starts: Vec<String> = startable(&manifest, &named, &order, &[lacks])
        .iter()
        .map(ToString::to_string)
        .collect();
    starts.sort();
    starts
}

#[test]
fn startable_keeps_a_dependency_that_another_selected_unit_needs() {
    assert_eq!(starts(&["api", "jobs"]), ["db", "jobs"]);
    assert_eq!(starts(&["api", "web"]), ["cache", "web"]);
    assert_eq!(starts(&["api", "db"]), ["db"], "a named unit starts");
    assert_eq!(starts(&["api"]), Vec::<String>::new());
    assert_eq!(starts(&["admin"]), Vec::<String>::new());
}

#[test]
fn startable_without_names_leaves_out_only_the_unit_and_what_depends_on_it() {
    assert_eq!(starts(&[]), ["cache", "db", "jobs", "web"]);
}
