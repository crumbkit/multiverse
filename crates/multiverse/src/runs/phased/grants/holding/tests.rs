//! Tests of which repository's approval a unit or a task needs, from the files
//! of whole workspaces. Every reference is made up, and no test reads one.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use phase::{
    AppName, Grant, GrantPlace, GrantRequest, GrantScope, Grants, Phase, SecretRead, SecretRequest,
    WorkspaceId,
};

use super::{Holding, combined_scope};
use crate::phase_plan::secrets::TaskSecrets;
use crate::record::{Checkout, Workspace};
use crate::runs::{GrantRepository, Granting, Runs};
use crate::testing::{unmade_clone, write};

/// The unit `api`, which runs outside the sandbox and reads its starmap file.
const OUTSIDE: &str = "[processes.api]\nargv = [\"true\"]\n";

/// The unit `api`, which runs inside the sandbox and reads its starmap file.
const INSIDE: &str = "[processes.api]\nargv = [\"true\"]\npermissions = {}\n";

/// The task `report`, which lists the secret TOKEN.
const REPORT: &str = "[tasks.report]\nargv = [\"true\"]\nsecrets = [\"TOKEN\"]\n";

/// The reference that every unit reads.
const SHELF: &str = "op://library/shelf/token";

/// Returns a starmap file with the secret TOKEN of `reference`.
fn token(reference: &str) -> String {
    format!(
        "[variables.TOKEN]\npurpose = \"One.\"\ntype = \"string\"\nunset = \"required\"\nshow = \"withheld\"\nsource = \"secret\"\nbind = {{ one-password = \"{reference}\" }}\n"
    )
}

/// What a workspace asks for: each repository, or `workspace NAME`, with each
/// thing that it asks for, such as `api outside` and `api op://library/a/b`.
type Asks = Vec<(String, Vec<String>)>;

/// Returns the asks of `repositories`, each of which asks for `what`.
fn all(repositories: &[&str], what: &[&str]) -> Asks {
    let what: Vec<String> = what.iter().map(|what| (*what).to_owned()).collect();
    let asks = repositories.iter();
    asks.map(|name| ((*name).to_owned(), what.clone()))
        .collect()
}

/// A state directory and its workspaces.
struct Place {
    /// The temporary directory.
    dir: tempfile::TempDir,
}

impl Place {
    fn new() -> Self {
        Self {
            dir: tempfile::tempdir().unwrap(),
        }
    }

    fn runs(&self) -> Runs {
        Runs::new(self.dir.path())
    }

    fn phase(&self) -> Phase {
        Phase::new(self.dir.path().join("phase"))
    }

    /// Returns the workspace `name` with a checkout for each of `checkouts`: the
    /// path of its source below `/nowhere`, its folder and its `mxv.toml`. Each
    /// has a starmap file with TOKEN. `own` is the workspace manifest.
    fn workspace(
        &self,
        name: &str,
        checkouts: &[(&str, &str, &str)],
        own: Option<&str>,
    ) -> Workspace {
        let path = self.dir.path().join("mxv").join(name);
        fs::create_dir_all(&path).unwrap();
        if let Some(own) = own {
            write(path.join("mxv.toml"), own);
        }
        write(path.join("starmap.toml"), token(SHELF));
        let checkouts = checkouts.iter().map(|(source, folder, manifest)| {
            let checkout = path.join(folder);
            fs::create_dir_all(&checkout).unwrap();
            if !manifest.is_empty() {
                write(checkout.join("mxv.toml"), manifest);
            }
            write(checkout.join("starmap.toml"), token(SHELF));
            Checkout::new(
                (*folder).to_owned(),
                &Path::new("/nowhere").join(source),
                checkout,
                name.to_owned(),
                "origin/main".to_owned(),
                unmade_clone(),
            )
        });
        let checkouts = checkouts.collect();
        let mut workspace = Workspace::new(name.parse().unwrap(), path, checkouts);
        workspace.id = Some(WorkspaceId::mint().unwrap());
        workspace
    }

    /// Returns what the units and tasks of `workspace` ask for, and grants it
    /// when `yes`.
    fn asked(&self, workspace: &Workspace, yes: bool) -> Asks {
        let runs = self.runs();
        let id = workspace.id.as_ref().unwrap();
        let manifest = workspace.manifest().unwrap().unwrap_or_default();
        let mut found: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut add = |repository: &GrantRepository, what: Vec<String>| {
            let kind = if repository.is_workspace() {
                "workspace "
            } else {
                ""
            };
            let name = format!("{kind}{}", repository.repository());
            found.entry(name).or_default().extend(what);
        };
        match runs.granting(id, workspace, &manifest, &[]).unwrap() {
            Granting::Covered => {}
            Granting::Asks(asks) => {
                for ask in asks {
                    let units = ask.units().into_iter();
                    let words = units.map(|unit| {
                        let writes = unit.writes.iter().map(|write| write.path.as_str());
                        let out = unit.outside.then_some("outside");
                        let what: Vec<&str> = out.into_iter().chain(writes).collect();
                        format!("{} {}", unit.unit, what.join(" "))
                    });
                    add(ask.grant_repository(), words.collect());
                    if yes {
                        runs.grant(&ask).unwrap();
                    }
                }
            }
            other @ (Granting::UnknownProcess(_) | Granting::Unrunnable(_)) => {
                panic!("{other:?}")
            }
        }
        let homes = workspace.task_homes().unwrap();
        let tasks = TaskSecrets::declared(workspace, &homes).unwrap();
        let units = runs.secret_granting(id, workspace, &manifest, &[]);
        let (of_tasks, refused) = runs.task_secret_granting(id, workspace, &manifest, &tasks);
        assert!(refused.is_empty(), "{refused:?}");
        for ask in units.unwrap().asks.into_iter().chain(of_tasks.asks) {
            let secrets = ask.secrets().iter();
            let words = secrets.map(|asked| {
                assert_eq!(asked.variable, "TOKEN");
                format!("{} {}", asked.consumer.entry(), asked.reference)
            });
            add(ask.grant_repository(), words.collect());
            if yes {
                runs.grant_secrets(&ask).unwrap();
            }
        }
        found.into_iter().collect()
    }

    /// Returns what `workspace` asks for.
    fn asks(&self, workspace: &Workspace) -> Asks {
        self.asked(workspace, false)
    }

    /// Grants what `workspace` asks for.
    fn yes(&self, workspace: &Workspace) {
        assert_ne!(self.asked(workspace, true), []);
        assert_eq!(self.asks(workspace), []);
    }

    /// Writes into the combined file of `workspace`, as mxv 0.27.0 did, that the
    /// unit or task `name` of `from` may run outside the sandbox, when `outside`,
    /// and read TOKEN.
    fn plant(&self, workspace: &Workspace, name: &str, from: &GrantPlace, outside: bool) {
        let scope = combined_scope(workspace).unwrap();
        let app: AppName = name.parse().unwrap();
        if outside {
            let request = GrantRequest::new(Grant::Unsandboxed, Some(from.clone()));
            let growth = Grants::default().growth(&BTreeMap::from([(app.clone(), request)]));
            self.phase().grant(&scope, &growth).unwrap();
        }
        let read = SecretRead::new("TOKEN", "1password", SHELF);
        let reads = BTreeMap::from([(app, SecretRequest::new(vec![read], Some(from.clone())))]);
        self.phase()
            .grant_secrets(&scope, &reads, crate::clock::wall_now())
            .unwrap();
    }

    /// Returns the grant files, by name.
    fn files(&self) -> Vec<PathBuf> {
        let entries = crate::store::entries(&self.dir.path().join("phase/grants"));
        let entries = entries.unwrap_or_default().into_iter();
        let mut files: Vec<PathBuf> = entries
            .filter(|entry| entry.name.ends_with(".json"))
            .map(|entry| entry.path)
            .collect();
        files.sort();
        files
    }
}

/// Returns the place of the repository at `/nowhere/<source>`.
fn checkout(source: &str) -> GrantPlace {
    GrantPlace::Checkout(Path::new("/nowhere").join(source))
}

/// The two approvals of the unit `api` that runs outside the sandbox.
const API: [&str; 2] = ["api outside", "api op://library/shelf/token"];

/// Checks that an approval of a repository in one combination holds in the next,
/// when `make` returns the workspace of the repositories in its second argument,
/// each of which asks for `what`.
fn once(what: &[&str], make: &dyn Fn(&Place, &str, [&str; 2]) -> Workspace) {
    let place = Place::new();
    let first = make(&place, "first", ["auth", "billing"]);
    assert_eq!(place.asks(&first), all(&["auth", "billing"], what));
    place.yes(&first);

    let second = make(&place, "second", ["auth", "cart"]);
    assert_eq!(
        place.asks(&second),
        all(&["cart"], what),
        "only the new one"
    );
    place.yes(&second);

    let third = make(&place, "third", ["billing", "cart"]);
    assert_eq!(place.asks(&third), []);
}

#[test]
fn a_repository_approved_beside_one_is_not_asked_about_beside_another() {
    once(&API, &|place, name, [one, two]| {
        place.workspace(name, &[(one, one, OUTSIDE), (two, two, OUTSIDE)], None)
    });
}

#[test]
fn a_unit_of_the_workspace_manifest_has_the_approval_of_the_repository_it_runs_in() {
    let make = |place: &Place, name: &str, repositories: [&str; 2]| {
        let units = repositories
            .map(|one| format!("[processes.{one}-tool]\nargv = [\"true\"]\ncwd = \"{one}\"\n"));
        let checkouts = repositories.map(|one| (one, one, ""));
        place.workspace(name, &checkouts, Some(&units.concat()))
    };
    let place = Place::new();
    let first = make(&place, "first", ["auth", "billing"]);
    place.yes(&first);

    let second = make(&place, "second", ["auth", "cart"]);
    assert_eq!(
        place.asks(&second),
        all(
            &["cart"],
            &["cart-tool outside", "cart-tool op://library/shelf/token"]
        )
    );
    place.yes(&second);
    assert_eq!(place.asks(&make(&place, "third", ["billing", "cart"])), []);
}

#[test]
fn a_task_has_the_approval_of_its_repository_in_every_combination() {
    let what = ["mxv-task-report op://library/shelf/token"];
    once(&what, &|place, name, [one, two]| {
        place.workspace(name, &[(one, one, REPORT), (two, two, REPORT)], None)
    });
    // The workspace manifest declares one task in a checkout.
    let place = Place::new();
    let own = |folder: &str| format!("{REPORT}dir = \"{folder}\"\n");
    let first = [("auth", "auth", ""), ("billing", "billing", "")];
    let first = place.workspace("first", &first, Some(&own("auth")));
    assert_eq!(place.asks(&first), all(&["auth"], &what));
    place.yes(&first);
    let checkouts = [("auth", "auth", ""), ("cart", "cart", "")];
    let second = place.workspace("second", &checkouts, Some(&own("auth")));
    assert_eq!(place.asks(&second), []);
    let third = place.workspace("third", &checkouts, Some(&own("cart")));
    assert_eq!(place.asks(&third), all(&["cart"], &what));
}

#[test]
fn an_approval_holds_whatever_folder_the_checkout_has_and_alone_as_beside_another() {
    let place = Place::new();
    let units = format!("{OUTSIDE}{REPORT}");
    let make = |name: &str, folder: &str, beside: bool| {
        let mut checkouts = vec![("shop", folder, &*units)];
        checkouts.extend(beside.then_some(("billing", "billing", "")));
        place.workspace(name, &checkouts, None)
    };
    for beside in [true, false] {
        place.yes(&make("first", "shop", beside));

        assert_eq!(place.asks(&make("folder", "Store.Front", beside)), []);
        assert_eq!(place.asks(&make("other", "shop", !beside)), []);

        for repository in GrantRepository::of(&make("gone", "shop", true)) {
            place.runs().revoke(&repository).unwrap();
        }
        assert_ne!(place.asks(&make("asks", "shop", beside)), []);
    }
}

#[test]
fn two_repositories_with_one_folder_name_share_no_approval() {
    let place = Place::new();
    let beside = ("billing", "billing", "");
    let mine = [("mine/shop", "shop", OUTSIDE), beside];
    place.yes(&place.workspace("first", &mine, None));

    let theirs = [("theirs/shop", "shop", OUTSIDE), beside];
    let second = place.workspace("second", &theirs, None);

    assert_eq!(place.asks(&second), all(&["shop"], &API));
}

#[test]
fn a_repository_that_declares_the_name_and_secret_of_an_approved_one_asks_for_itself() {
    let place = Place::new();
    let shop = ("shop", "shop", OUTSIDE);
    place.yes(&place.workspace("first", &[shop], None));
    let units = format!("{OUTSIDE}{REPORT}");

    for (name, folder) in [("beside", "stranger"), ("like", "shop-2"), ("under", "a")] {
        let checkouts = [shop, ("stranger", folder, &*units)];
        let workspace = place.workspace(name, &checkouts, None);
        let mut what = API.to_vec();
        what.push("mxv-task-report op://library/shelf/token");
        assert_eq!(
            place.asks(&workspace),
            all(&["stranger"], &what),
            "{folder}"
        );
    }
}

#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test links the manifest to another repository's file"
)]
fn a_linked_workspace_manifest_has_no_repositorys_approval_and_gives_none() {
    for hard in [false, true] {
        let place = Place::new();
        let shop = ("shop", "shop", OUTSIDE);
        place.yes(&place.workspace("first", &[shop], None));
        let before = place.files();
        let checkouts = [("shop", "shop", ""), ("stranger", "stranger", "")];
        let workspace = place.workspace("second", &checkouts, None);
        let theirs = workspace.path.join("stranger/units.toml");
        write(
            &theirs,
            format!("[processes.api]\nargv = [\"true\"]\ncwd = \"shop\"\n{REPORT}dir = \"shop\"\n"),
        );
        let own = workspace.path.join("mxv.toml");
        if hard {
            fs::hard_link(&theirs, own).unwrap();
        } else {
            std::os::unix::fs::symlink(&theirs, own).unwrap();
        }
        let mut what = API.to_vec();
        what.push("mxv-task-report op://library/shelf/token");

        assert_eq!(place.asks(&workspace), all(&["workspace second"], &what));

        place.yes(&workspace);
        let after = place.files();
        assert_eq!(after.len(), before.len() + 2, "{after:?}");
        assert!(before.iter().all(|file| after.contains(file)));
        // The yes gave the repository nothing.
        let alone = place.workspace("third", &[("shop", "shop", REPORT)], None);
        assert_eq!(place.asks(&alone).len(), 1);
    }
}

#[test]
fn a_unit_whose_directory_is_in_no_checkout_asks_in_each_workspace() {
    let place = Place::new();
    let checkouts = [("shop", "shop", ""), ("billing", "billing", "")];
    let own = "[processes.tunnel]\nargv = [\"true\"]\n";
    for name in ["one", "two"] {
        let workspace = place.workspace(name, &checkouts, Some(own));
        let whose = format!("workspace {name}");
        let what = ["tunnel outside", "tunnel op://library/shelf/token"];
        assert_eq!(place.asks(&workspace), all(&[&whose], &what));
        place.yes(&workspace);
    }
}

#[test]
fn a_directory_that_leaves_one_checkout_belongs_to_where_it_ends() {
    let place = Place::new();
    let shop = ("shop", "shop", REPORT);
    place.yes(&place.workspace("first", &[shop], None));
    let checkouts = [("shop", "shop", ""), ("billing", "billing", "")];
    for (name, dir, whose) in [
        ("other", "shop/../billing", "billing"),
        ("none", "shop/..", "workspace none"),
    ] {
        let own = format!("{REPORT}dir = \"{dir}\"\n");
        let workspace = place.workspace(name, &checkouts, Some(&own));

        let what = ["mxv-task-report op://library/shelf/token"];
        assert_eq!(place.asks(&workspace), all(&[whose], &what));
    }
}

#[test]
fn two_units_that_share_one_approval_are_each_compared_and_their_asks_added() {
    let own_of = |unit: &str| unit.replace("argv", "cwd = \"shop\"\nargv");
    for (own, declared) in [(OUTSIDE, INSIDE), (INSIDE, OUTSIDE)] {
        let place = Place::new();
        let make = |name: &str, own: &str| {
            let checkouts = [("shop", "shop", declared), ("billing", "billing", "")];
            place.workspace(name, &checkouts, Some(own))
        };
        let own = own_of(own);
        let workspace = make("first", &own);
        // The two units read TOKEN from two files with a reference each.
        write(
            workspace.path.join("shop/other.toml"),
            token("op://library/other/token"),
        );
        write(
            workspace.path.join("mxv.toml"),
            format!("{own}starmap = \"shop/other.toml\"\n"),
        );

        let asks = place.asks(&workspace);

        assert_eq!(asks.len(), 1);
        assert_eq!(asks[0].0, "shop");
        let mut what = asks[0].1.clone();
        what.sort();
        assert_eq!(
            what,
            [
                "api op://library/other/token",
                "api op://library/shelf/token",
                "api outside"
            ]
        );
        place.yes(&workspace);
    }
    // The approval of the unit inside the sandbox covers no unit outside it.
    let place = Place::new();
    let checkouts = [("shop", "shop", INSIDE), ("billing", "billing", "")];
    place.yes(&place.workspace("first", &checkouts, None));
    let both = place.workspace("second", &checkouts, Some(&own_of(OUTSIDE)));
    assert_eq!(place.asks(&both), all(&["shop"], &["api outside"]));
}

#[test]
fn one_repository_checked_out_twice_asks_once_for_what_either_checkout_needs() {
    let place = Place::new();
    let writes = "[processes.api]\nargv = [\"true\"]\npermissions = { write = [\"data\"] }\n";
    let more = writes.replace("data", "logs");
    let checkouts = [("shop", "shop", writes), ("shop", "shop-next", &*more)];
    let workspace = place.workspace("first", &checkouts, None);

    let what = ["api data logs", "api op://library/shelf/token"];
    assert_eq!(place.asks(&workspace), all(&["shop"], &what));
    place.yes(&workspace);
}

#[test]
fn a_new_reference_is_all_that_is_asked_and_no_other_workspace_asks_for_it() {
    let place = Place::new();
    let shop = ("shop", "shop", OUTSIDE);
    let billing = ("billing", "billing", OUTSIDE);
    let first = place.workspace("first", &[shop, billing], None);
    let second = place.workspace("second", &[shop], None);
    place.yes(&first);
    let changed = "op://library/changed/token";
    for workspace in [&first, &second] {
        write(workspace.path.join("shop/starmap.toml"), token(changed));
    }

    let what = [format!("api {changed}")];
    assert_eq!(place.asks(&first), all(&["shop"], &[&what[0]]));
    place.yes(&first);

    assert_eq!(place.asks(&second), []);
}

#[test]
fn an_approval_of_an_earlier_mxv_covers_its_repository_in_another_combination() {
    let place = Place::new();
    let units = format!("{OUTSIDE}{REPORT}");
    let checkouts = [("shop", "store", &*units), ("billing", "billing", "")];
    let old = place.workspace("old", &checkouts, None);
    place.plant(&old, "store-api", &checkout("shop"), true);
    place.plant(&old, "mxv-task-report", &checkout("shop"), false);
    let before = place.files();
    assert_eq!(place.asks(&old), []);

    let checkouts = [("shop", "shop", &*units), ("cart", "cart", OUTSIDE)];
    let new = place.workspace("new", &checkouts, None);
    assert_eq!(place.asks(&new), all(&["cart"], &API));
    place.yes(&new);

    // The yes wrote the two files of `cart` alone, and copied nothing.
    let after = place.files();
    assert_eq!(after.len(), before.len() + 2, "{after:?}");
    let alone = place.workspace("alone", &[("shop", "shop", &*units)], None);
    assert_eq!(place.asks(&alone), []);
}

#[test]
fn an_old_approval_of_a_workspace_manifest_covers_its_unit_in_that_combination_alone() {
    let place = Place::new();
    let own =
        format!("[processes.web]\nargv = [\"true\"]\ncwd = \"shop\"\n{REPORT}dir = \"shop\"\n");
    let billing = ("billing", "billing", "");
    let same = [("shop", "shop", ""), billing];
    let old = place.workspace("old", &same, Some(&own));
    place.plant(&old, "web", &GrantPlace::Workspace, true);
    place.plant(&old, "mxv-task-report", &GrantPlace::Workspace, false);
    assert_eq!(place.asks(&old), []);
    assert_eq!(place.asks(&place.workspace("same", &same, Some(&own))), []);

    let what = [
        "web outside",
        "web op://library/shelf/token",
        "mxv-task-report op://library/shelf/token",
    ];
    for (name, other) in [
        ("more", vec![same[0], billing, ("cart", "cart", "")]),
        ("other", vec![same[0], ("cart", "cart", "")]),
        ("folder", vec![same[0], ("billing", "bills", "")]),
    ] {
        let workspace = place.workspace(name, &other, Some(&own));
        assert_eq!(place.asks(&workspace), all(&["shop"], &what), "{name}");
    }
    // A unit of that name in the repository's own file has no share in it.
    let theirs = OUTSIDE.replace("api", "web");
    let checkouts = [("shop", "shop", &*theirs), billing];
    let declared = place.workspace("declared", &checkouts, None);
    assert_eq!(place.asks(&declared), all(&["shop"], &what[..2]));
    let both = place.workspace("both", &checkouts, Some(&own));
    assert_eq!(place.asks(&both), all(&["shop"], &what[..2]));
}

#[test]
fn a_damaged_old_file_stops_no_approved_repository_and_the_other_one_asks() {
    let place = Place::new();
    let shop = ("shop", "shop", OUTSIDE);
    place.yes(&place.workspace("first", &[shop], None));
    let both = place.workspace("both", &[shop, ("billing", "billing", OUTSIDE)], None);
    place.plant(&both, "billing-api", &checkout("billing"), true);
    assert_eq!(place.asks(&both), []);
    let alone = place.files();
    let old = combined_scope(&both).unwrap();
    for file in alone {
        let name = file.file_name().unwrap().to_string_lossy();
        if name.starts_with(&format!("{}-", old.label())) {
            write(&file, "{");
        }
    }

    assert_eq!(place.asks(&both), all(&["billing"], &API));
}

#[test]
fn a_revoke_through_one_combination_holds_in_every_other_and_removes_the_old_file() {
    let place = Place::new();
    let shop = ("shop", "shop", OUTSIDE);
    let first = place.workspace("first", &[shop, ("billing", "billing", OUTSIDE)], None);
    let second = place.workspace("second", &[shop, ("cart", "cart", OUTSIDE)], None);
    place.plant(&first, "shop-api", &checkout("shop"), true);
    place.yes(&second);
    place.yes(&first);
    let names: Vec<_> = GrantRepository::of(&first)
        .iter()
        .map(|repository| {
            (
                repository.repository().to_owned(),
                repository.is_workspace(),
            )
        })
        .collect();
    let named = [("billing", false), ("shop", false), ("first", true)];
    assert_eq!(names, named.map(|(name, own)| (name.to_owned(), own)));

    for repository in GrantRepository::of(&first) {
        place.runs().revoke(&repository).unwrap();
    }

    assert_eq!(place.asks(&first), all(&["billing", "shop"], &API));
    assert_eq!(place.asks(&second), all(&["shop"], &API));
    let old = combined_scope(&first).unwrap();
    assert_eq!(place.phase().held(&old), phase::Revoked::default());
}

#[test]
fn two_yeses_for_one_repository_from_two_combinations_keep_both_additions() {
    let place = Place::new();
    let worker = OUTSIDE.replace("api", "worker");
    let first = [("shop", "shop", OUTSIDE), ("billing", "billing", "")];
    let first = place.workspace("first", &first, None);
    let second = [("shop", "store", &*worker), ("cart", "cart", "")];
    let second = place.workspace("second", &second, None);

    // Both are compared before either yes, so the second one is stale when mxv
    // records it.
    let runs = place.runs();
    let compared = [&first, &second].map(|workspace| {
        let id = workspace.id.as_ref().unwrap();
        let manifest = workspace.manifest().unwrap().unwrap();
        let Granting::Asks(permissions) = runs.granting(id, workspace, &manifest, &[]).unwrap()
        else {
            panic!("{workspace:?} asks for nothing")
        };
        let secrets = runs.secret_granting(id, workspace, &manifest, &[]);
        (permissions, secrets.unwrap().asks)
    });
    for (permissions, secrets) in &compared {
        assert_eq!((permissions.len(), secrets.len()), (1, 1));
        runs.grant(&permissions[0]).unwrap();
        runs.grant_secrets(&secrets[0]).unwrap();
    }

    let both = format!("{OUTSIDE}{worker}");
    let third = place.workspace("third", &[("shop", "shop", &*both)], None);
    assert_eq!(place.asks(&third), []);
}

#[test]
fn an_unreadable_secret_file_keeps_no_other_repository_from_its_ask() {
    let place = Place::new();
    let alone = place.workspace("alone", &[("shop", "shop", INSIDE)], None);
    place.yes(&alone);
    let mut files = place.files();
    files.retain(|file| file.to_string_lossy().ends_with(".secrets.json"));
    write(files.remove(0), "{");
    let manifest = format!("{INSIDE}{REPORT}");
    let checkouts = ["shop", "billing"].map(|name| (name, name, &*manifest));
    let both = place.workspace("both", &checkouts, None);
    let runs = place.runs();
    let id = both.id.as_ref().unwrap();
    let merged = both.manifest().unwrap().unwrap();
    let tasks = TaskSecrets::declared(&both, &both.task_homes().unwrap()).unwrap();

    let units = runs.secret_granting(id, &both, &merged, &[]).unwrap();
    let (of_tasks, refused) = runs.task_secret_granting(id, &both, &merged, &tasks);

    assert!(refused.is_empty(), "{refused:?}");
    for found in [units, of_tasks] {
        let asks = found.asks.iter().map(|ask| ask.grant_repository());
        let unread = found.unread.iter().map(|(repository, _)| repository);
        let names = |of: Vec<&GrantRepository>| -> Vec<String> {
            of.iter().map(|one| one.repository().to_owned()).collect()
        };
        assert_eq!(names(asks.collect()), ["billing"]);
        assert_eq!(names(unread.collect()), ["shop"]);
    }
}

#[test]
fn what_no_file_is_known_to_declare_belongs_to_the_workspace() {
    let place = Place::new();
    let checkouts = [("shop", "shop", OUTSIDE), ("billing", "billing", "")];
    let workspace = place.workspace("first", &checkouts, None);
    let id = workspace.id.clone().unwrap();
    let unit: AppName = "shop-api".parse().unwrap();
    let mut manifest = workspace.manifest().unwrap().unwrap();
    let of = |manifest: &_| Holding::of_unit(&workspace, &id, manifest, &unit);
    assert!(!of(&manifest).repository.is_workspace());

    manifest.declared_by.clear();

    let holding = of(&manifest);
    assert!(holding.repository.is_workspace());
    assert_eq!(holding.entry, unit);
    assert_eq!(
        Holding::of_known_unit(&workspace, None, &manifest, &unit).map(|_| ()),
        None
    );
}

#[test]
fn one_checkout_has_the_file_that_the_last_version_gave_its_repository() {
    let place = Place::new();
    let workspace = place.workspace("first", &[("shop", "store", OUTSIDE)], None);
    let repositories = GrantRepository::of(&workspace);
    let shop = GrantScope::new("shop", [PathBuf::from("/nowhere/shop")]);
    assert_eq!(repositories[0].scope(), &shop);
    let id = PathBuf::from(workspace.id.as_ref().unwrap().as_str());
    assert_eq!(repositories[1].scope(), &GrantScope::new("first", [id]));
}
