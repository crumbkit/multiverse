use std::path::Path;

use super::{named, own, renamed};
use crate::manifest::{Manifest, ManifestProblem};
use crate::service::native::mysql::DatabaseProblem;

fn manifest(services: &[&str]) -> Manifest {
    let text: String = services
        .iter()
        .map(|name| format!("[service.\"{name}\"]\nkind = \"mysql\"\n\n"))
        .collect();
    Manifest::parse(&text, Path::new("/w/app/mxv.toml")).unwrap()
}

fn problem(
    result: Result<Manifest, crate::manifest::ManifestError>,
) -> (Option<String>, String, DatabaseProblem) {
    let ManifestProblem::MysqlDatabase {
        checkout,
        service,
        problem,
    } = result.unwrap_err().problem
    else {
        panic!("not a mysql database problem");
    };
    (checkout, service, *problem)
}

#[test]
fn a_checkouts_own_file_gives_its_databases_the_checkouts_prefix() {
    let found = own(manifest(&["db"]), "My App", Path::new("/w/app/mxv.toml")).unwrap();
    assert_eq!(found.mysql_prefix.as_deref(), Some("my-app"));
    assert!(
        found.services.contains_key("db"),
        "the service keeps its name"
    );
}

#[test]
fn a_prefixed_database_over_64_bytes_names_the_checkout() {
    let folder = "a".repeat(62);
    let (checkout, service, problem) = problem(own(
        manifest(&["db"]),
        &folder,
        Path::new("/w/app/mxv.toml"),
    ));
    assert_eq!(checkout.as_deref(), Some(folder.as_str()));
    assert_eq!(service, "db");
    assert!(
        matches!(problem, DatabaseProblem::TooLong { .. }),
        "{problem}"
    );
}

#[test]
fn a_workspace_service_named_after_a_mysql_schema_is_refused() {
    let (checkout, service, problem) = problem(named(manifest(&["sys"]), Path::new("/w/mxv.toml")));
    assert_eq!((checkout, service.as_str()), (None, "sys"));
    assert!(
        matches!(problem, DatabaseProblem::System { .. }),
        "{problem}"
    );
}

#[test]
fn two_databases_that_differ_only_in_case_are_refused() {
    let (_, service, problem) = problem(named(
        manifest(&["API-db", "api-db"]),
        Path::new("/w/mxv.toml"),
    ));
    assert!(
        matches!(problem, DatabaseProblem::CaseClash { .. }),
        "{problem}"
    );
    assert!(service == "API-db" || service == "api-db", "{service}");
}

#[test]
fn a_merged_checkouts_database_names_the_bare_service() {
    let folder = "b".repeat(62);
    // A merged manifest renames the service past the length that a
    // manifest's own service name may have.
    let mut merged = manifest(&["db"]);
    let service = merged.services.remove("db").unwrap();
    merged.services.insert(format!("{folder}-db"), service);
    let (checkout, service, _) = problem(renamed(
        merged,
        &folder,
        &folder,
        Path::new("/w/b/mxv.toml"),
    ));
    assert_eq!(checkout.as_deref(), Some(folder.as_str()));
    assert_eq!(service, "db");
}

#[test]
fn names_that_mysql_holds_pass() {
    assert!(
        named(
            manifest(&["db", "api_db", "api-db"]),
            Path::new("/w/mxv.toml")
        )
        .is_ok()
    );
}
