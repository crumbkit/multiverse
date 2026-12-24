use std::path::Path;

use phase::AppName;

use crate::manifest::{Manifest, Selected, UnknownUnit};

/// A manifest with the postgres service `db`, the redis service `cache`,
/// the process `web`, which needs `db` and depends on the container
/// `queue`, and the process `db_tools`.
const MANIFEST: &str = r#"
[service.db]
kind = "postgres"

[service.cache]
kind = "redis"

[containers.queue]
image = "redis:7.4.1"

[processes.web]
argv = ["web"]
needs = ["db"]
depends_on = ["queue"]

[processes.cache]
argv = ["cache"]
"#;

fn manifest() -> Manifest {
    Manifest::parse(MANIFEST, Path::new("/repo/mxv.toml")).unwrap()
}

fn names(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}

fn units(names: &[&str]) -> Vec<AppName> {
    names.iter().map(|name| name.parse().unwrap()).collect()
}

#[test]
fn no_name_selects_every_unit_and_the_services() {
    assert_eq!(
        manifest().selection(&[]),
        Ok(Selected {
            units: units(&["cache", "queue", "web"]),
            services: true,
        })
    );
}

#[test]
fn no_name_of_a_manifest_without_services_selects_every_unit_alone() {
    let manifest = Manifest::parse(
        "[processes.web]\nargv = [\"web\"]\n",
        Path::new("/repo/mxv.toml"),
    )
    .unwrap();
    assert_eq!(
        manifest.selection(&[]),
        Ok(Selected {
            units: units(&["web"]),
            services: false,
        })
    );
}

#[test]
fn a_process_selects_it_after_its_dependencies_and_no_service() {
    assert_eq!(
        manifest().selection(&names(&["web"])),
        Ok(Selected {
            units: units(&["queue", "web"]),
            services: false,
        })
    );
}

#[test]
fn each_service_app_selects_the_services_and_no_unit() {
    for app in manifest().service_apps() {
        assert_eq!(
            manifest().selection(std::slice::from_ref(&app)),
            Ok(Selected {
                units: Vec::new(),
                services: true,
            }),
            "{app}"
        );
    }
}

#[test]
fn a_services_own_name_selects_the_services_and_no_unit() {
    assert_eq!(
        manifest().selection(&names(&["db"])),
        Ok(Selected {
            units: Vec::new(),
            services: true,
        })
    );
}

#[test]
fn a_process_named_like_a_service_selects_the_process() {
    assert_eq!(
        manifest().selection(&names(&["cache"])),
        Ok(Selected {
            units: units(&["cache"]),
            services: false,
        })
    );
}

#[test]
fn a_process_and_a_service_app_select_both() {
    assert_eq!(
        manifest().selection(&names(&["mxv-postgres", "web"])),
        Ok(Selected {
            units: units(&["queue", "web"]),
            services: true,
        })
    );
}

#[test]
fn a_service_app_that_the_manifest_does_not_run_returns_its_name() {
    assert_eq!(
        manifest().selection(&names(&["mxv-mysql"])),
        Err(UnknownUnit::new("mxv-mysql"))
    );
}

#[test]
fn an_unknown_name_returns_it() {
    assert_eq!(
        manifest().selection(&names(&["web", "search"])),
        Err(UnknownUnit::new("search"))
    );
}

#[test]
fn a_manifest_without_services_refuses_mxv_provision() {
    let manifest = Manifest::parse(
        "[processes.web]\nargv = [\"web\"]\n",
        Path::new("/repo/mxv.toml"),
    )
    .unwrap();
    assert_eq!(
        manifest.selection(&names(&["mxv-provision"])),
        Err(UnknownUnit::new("mxv-provision"))
    );
}

#[test]
fn an_unknown_name_is_returned_as_it_was_typed_and_the_first_of_several() {
    for typed in ["Web!", "WEB", "", "DB", "web/api"] {
        let unknown = manifest()
            .selection(&names(&["web", typed, "gone"]))
            .unwrap_err();
        assert_eq!(unknown.name(), typed);
    }
}
