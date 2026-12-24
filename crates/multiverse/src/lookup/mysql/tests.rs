use std::path::Path;

use super::{named, own, renamed};
use crate::manifest::{Manifest, ManifestProblem};
use crate::service::native::mysql::{DatabaseProblem, account};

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

/// A manifest in which two names get one account: its units, each with the
/// mysql services it needs, its mysql services, the two names and the
/// account, each as a message prints it.
struct Clash {
    kind: &'static str,
    units: &'static [(&'static str, &'static [&'static str])],
    services: &'static [&'static str],
    names: [&'static str; 2],
    account: &'static str,
}

/// One clash of each kind in the workspace manifest, whose names take no
/// prefix.
const WORKSPACE_CLASHES: [Clash; 4] = [
    Clash {
        kind: "two units of one service",
        units: &[
            ("checkout-payments-worker-59765", &["db"]),
            ("checkout-payments-worker-60970", &["db"]),
        ],
        services: &["db"],
        names: [
            "checkout-payments-worker-59765.db",
            "checkout-payments-worker-60970.db",
        ],
        account: "checkout-payments-worke-ca16e5d1",
    },
    Clash {
        kind: "two units of two services",
        units: &[
            ("checkout-payments-worker-49976", &["db0"]),
            ("checkout-payments-worker-86949", &["db1"]),
        ],
        services: &["db0", "db1"],
        names: [
            "checkout-payments-worker-49976.db0",
            "checkout-payments-worker-86949.db1",
        ],
        account: "checkout-payments-worke-41e58df7",
    },
    Clash {
        kind: "one unit that needs two services",
        units: &[(
            "web",
            &[
                "checkout-payments-store-82879",
                "checkout-payments-store-103883",
            ],
        )],
        services: &[
            "checkout-payments-store-82879",
            "checkout-payments-store-103883",
        ],
        names: [
            "web.checkout-payments-store-82879",
            "web.checkout-payments-store-103883",
        ],
        account: "web.checkout-payments-s-99247f72",
    },
    Clash {
        kind: "the tasks of two services",
        units: &[],
        services: &[
            "checkout-payments-store-19603",
            "checkout-payments-store-107834",
        ],
        names: [
            "mxv-task.checkout-payments-store-19603",
            "mxv-task.checkout-payments-store-107834",
        ],
        account: "mxv-task.checkout-payme-76044b46",
    },
];

/// One clash of each kind in the own file of the checkout `app`, whose names
/// take the prefix `app`.
const CHECKOUT_CLASHES: [Clash; 4] = [
    Clash {
        kind: "two units of one service",
        units: &[
            ("checkout-payments-worker-30468", &["db"]),
            ("checkout-payments-worker-61848", &["db"]),
        ],
        services: &["db"],
        names: [
            "app-checkout-payments-worker-30468.app-db",
            "app-checkout-payments-worker-61848.app-db",
        ],
        account: "app-checkout-payments-w-91914f29",
    },
    Clash {
        kind: "two units of two services",
        units: &[
            ("checkout-payments-worker-8298", &["db0"]),
            ("checkout-payments-worker-85083", &["db1"]),
        ],
        services: &["db0", "db1"],
        names: [
            "app-checkout-payments-worker-8298.app-db0",
            "app-checkout-payments-worker-85083.app-db1",
        ],
        account: "app-checkout-payments-w-8be941d9",
    },
    Clash {
        kind: "one unit that needs two services",
        units: &[(
            "web",
            &[
                "checkout-payments-store-49947",
                "checkout-payments-store-56148",
            ],
        )],
        services: &[
            "checkout-payments-store-49947",
            "checkout-payments-store-56148",
        ],
        names: [
            "app-web.app-checkout-payments-store-49947",
            "app-web.app-checkout-payments-store-56148",
        ],
        account: "app-web.app-checkout-pa-bb77b8ab",
    },
    Clash {
        kind: "the tasks of two services",
        units: &[],
        services: &[
            "checkout-payments-store-27514",
            "checkout-payments-store-40294",
        ],
        names: [
            "mxv-task.app-checkout-payments-store-27514",
            "mxv-task.app-checkout-payments-store-40294",
        ],
        account: "mxv-task.app-checkout-p-20aea770",
    },
];

/// Returns the manifest of `units`, each with the services it needs, and
/// the mysql services `services`, with `rename` applied to every name.
fn declared(
    units: &[(&str, &[&str])],
    services: &[&str],
    rename: &dyn Fn(&str) -> String,
) -> Manifest {
    let mut text: String = services
        .iter()
        .map(|name| format!("[service.{}]\nkind = \"mysql\"\n\n", rename(name)))
        .collect();
    for (unit, needs) in units {
        let needs: Vec<String> = needs
            .iter()
            .map(|need| format!("\"{}\"", rename(need)))
            .collect();
        text.push_str(&format!(
            "[processes.{}]\nargv = [\"true\"]\nneeds = [{}]\n\n",
            rename(unit),
            needs.join(", ")
        ));
    }
    Manifest::parse(&text, Path::new("/w/app/mxv.toml")).unwrap()
}

impl Clash {
    /// Returns the manifest of the clash, once its two names give one
    /// account.
    fn manifest(&self) -> Manifest {
        for name in self.names {
            let (unit, database) = name.split_once('.').unwrap();
            assert_eq!(account(unit, database), self.account, "{}", self.kind);
        }
        declared(self.units, self.services, &str::to_owned)
    }

    /// Asserts that `result` refuses the clash, for the checkout
    /// `checkout`, with its two names and its account.
    fn assert_refused(
        &self,
        result: Result<Manifest, crate::manifest::ManifestError>,
        checkout: Option<&str>,
    ) {
        assert!(result.is_err(), "{} is accepted", self.kind);
        let (found, service, problem) = problem(result);
        assert_eq!(found.as_deref(), checkout, "{}", self.kind);
        assert!(self.services.contains(&service.as_str()), "{service}");
        let DatabaseProblem::AccountClash {
            name,
            other,
            account,
        } = problem
        else {
            panic!("{}: {problem}", self.kind);
        };
        let mut names = [name.as_str(), other.as_str()];
        names.sort_unstable();
        let mut expected = self.names;
        expected.sort_unstable();
        assert_eq!(names, expected, "{}", self.kind);
        assert_eq!(account, self.account, "{}", self.kind);
    }

    /// Asserts that the workspace manifest of the clash is refused.
    fn assert_refused_in_a_workspace_manifest(&self) {
        self.assert_refused(named(self.manifest(), Path::new("/w/mxv.toml")), None);
    }

    /// Asserts that the clash is refused in the own file of the checkout
    /// `app`, both alone and with its services renamed for a merged manifest.
    fn assert_refused_in_a_checkout(&self) {
        let path = Path::new("/w/app/mxv.toml");
        self.assert_refused(own(self.manifest(), "app", path), Some("app"));
        let merged = self
            .manifest()
            .services_renamed(&|name| format!("app-{name}"));
        self.assert_refused(renamed(merged, "app", "app", path), Some("app"));
    }
}

#[test]
fn two_units_of_one_service_with_one_account_are_refused() {
    WORKSPACE_CLASHES[0].assert_refused_in_a_workspace_manifest();
}

#[test]
fn two_units_of_two_services_with_one_account_are_refused() {
    WORKSPACE_CLASHES[1].assert_refused_in_a_workspace_manifest();
}

#[test]
fn one_unit_with_one_account_for_two_services_is_refused() {
    WORKSPACE_CLASHES[2].assert_refused_in_a_workspace_manifest();
}

#[test]
fn the_tasks_of_two_services_with_one_account_are_refused() {
    WORKSPACE_CLASHES[3].assert_refused_in_a_workspace_manifest();
}

#[test]
fn two_units_of_one_service_of_a_checkout_with_one_account_are_refused() {
    CHECKOUT_CLASHES[0].assert_refused_in_a_checkout();
}

#[test]
fn two_units_of_two_services_of_a_checkout_with_one_account_are_refused() {
    CHECKOUT_CLASHES[1].assert_refused_in_a_checkout();
}

#[test]
fn one_unit_of_a_checkout_with_one_account_for_two_services_is_refused() {
    CHECKOUT_CLASHES[2].assert_refused_in_a_checkout();
}

#[test]
fn the_tasks_of_two_services_of_a_checkout_with_one_account_are_refused() {
    CHECKOUT_CLASHES[3].assert_refused_in_a_checkout();
}

#[test]
fn an_account_name_that_is_another_ones_shortened_name_is_refused() {
    let clash = Clash {
        kind: "a name of 32 bytes that another name shortens to",
        units: &[(
            "web",
            &[
                "checkout-payments-store-82879",
                "checkout-payments-s-99247f72",
            ],
        )],
        services: &[
            "checkout-payments-store-82879",
            "checkout-payments-s-99247f72",
        ],
        names: [
            "web.checkout-payments-store-82879",
            "web.checkout-payments-s-99247f72",
        ],
        account: "web.checkout-payments-s-99247f72",
    };
    clash.assert_refused_in_a_workspace_manifest();
}

#[test]
fn renaming_any_unit_or_service_of_a_clash_ends_it() {
    for clash in WORKSPACE_CLASHES.iter().chain(&CHECKOUT_CLASHES) {
        let checkout = clash.names[0].contains(".app-");
        let names = clash
            .units
            .iter()
            .map(|(unit, _)| unit)
            .chain(clash.services);
        for renamed_name in names {
            let manifest = declared(clash.units, clash.services, &|name| {
                if name == *renamed_name {
                    format!("{name}-2")
                } else {
                    name.to_owned()
                }
            });
            let path = Path::new("/w/app/mxv.toml");
            let result = if checkout {
                own(manifest, "app", path)
            } else {
                named(manifest, path)
            };
            assert!(
                result.is_ok(),
                "{}: renaming {renamed_name} leaves a clash",
                clash.kind
            );
        }
    }
}

#[test]
fn long_names_with_one_start_and_accounts_of_their_own_pass() {
    let units: &[(&str, &[&str])] = &[
        ("checkout-payments-worker-1", &["orders-db"]),
        ("checkout-payments-worker-2", &["orders-db"]),
    ];
    let manifest = || declared(units, &["orders-db"], &str::to_owned);
    assert!(named(manifest(), Path::new("/w/mxv.toml")).is_ok());
    assert!(own(manifest(), "app", Path::new("/w/app/mxv.toml")).is_ok());
}

#[test]
fn a_unit_named_task_in_the_folder_mxv_is_no_clash_of_shortened_names() {
    // The unit's name and the tasks' name are both `mxv-task.mxv-db`, so
    // nothing is shortened.
    let manifest = declared(&[("task", &["db"])], &["db"], &str::to_owned);
    assert!(own(manifest, "mxv", Path::new("/w/mxv/mxv.toml")).is_ok());
}
