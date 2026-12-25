//! Tests of the wait that the units of one command share, with a store in
//! memory. Every reference and every value is made up.

#![expect(
    clippy::disallowed_methods,
    reason = "the tests write a checkout and measure a wait"
)]

use std::io::Write;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use starmap::Secret;
use starmap_resolve::{Lookup, Resolver, SecretError};
use tempfile::TempDir;

use crate::manifest::Manifest;
use crate::phase_plan::CallerEnvironment;
use crate::phase_plan::secrets::{SecretFailure, SecretProblem, SecretStores};
use crate::record::{Checkout, Workspace};
use crate::runs::{Admission, Asked, BuildEnd, Granting, Place, Runs, Starting};
use crate::store::{Created, Store};
use crate::testing::{unmade_clone, write};

/// The value that the store gives.
const VALUE: &str = "made-up-value";

/// Two units that read a 1Password reference each, and one that reads a value
/// that the Keychain generates.
const MANIFEST: &str = "[processes.api]\nargv = [\"true\"]\nstarmap = \"token.toml\"\n[processes.worker]\nargv = [\"true\"]\nstarmap = \"token.toml\"\n[processes.zeta]\nargv = [\"true\"]\nstarmap = \"key.toml\"\n";

/// A store that counts the references it is asked for, and answers each or lets
/// its deadline pass.
struct Slow {
    /// How often it was asked for a reference.
    asked: Arc<AtomicUsize>,
    /// Whether it answers.
    answers: bool,
}

impl Resolver for Slow {
    fn resolve(&self, lookup: Lookup<'_>, deadline: Instant) -> Result<Secret, SecretError> {
        if matches!(lookup, Lookup::Reference { .. }) {
            self.asked.fetch_add(1, Ordering::SeqCst);
            if !self.answers {
                std::thread::sleep(deadline.saturating_duration_since(Instant::now()));
                return Err(SecretError::Deadline);
            }
        }
        Ok(Secret::new(VALUE.to_owned()))
    }
}

/// An admission that no build asks for a place.
struct Never;

impl Admission for Never {
    fn admit(&mut self, _: &Asked<'_>) -> Box<dyn Place> {
        panic!("no unit declares a build");
    }

    fn output(&self) -> Box<dyn Write + Send> {
        panic!("no unit declares a build");
    }
}

/// Runs the builds of [`MANIFEST`], which has none, with a store that answers or
/// not, as `answers` says, and a wait of `wait` for the unlock. Returns what
/// `check` makes of the end, and how often the store was asked for a reference.
fn built<T>(answers: bool, wait: Duration, check: impl FnOnce(BuildEnd<'_>) -> T) -> (T, usize) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("cart");
    let checkout = path.join("app");
    std::fs::create_dir_all(&checkout).unwrap();
    let head = "purpose = \"One.\"\ntype = \"string\"\nunset = \"required\"\nshow = \"withheld\"\n";
    write(
        checkout.join("token.toml"),
        format!(
            "[variables.TOKEN]\n{head}source = \"secret\"\nbind = {{ one-password = \"op://acme-staging/shop/token\" }}\n"
        ),
    );
    write(
        checkout.join("key.toml"),
        format!("[variables.KEY]\n{head}source = \"generated\"\n"),
    );
    let runs = Runs::new(dir.path()).with_unlock_wait(wait);
    built_in(&dir, runs, MANIFEST, answers, check)
}

/// Runs the builds of `manifest`, which has none, in the workspace `cart` of
/// `dir`, whose checkout `app` holds the starmap files, with `runs` and a store
/// that answers or not, as `answers` says, and returns what [`built`] does.
fn built_in<T>(
    dir: &TempDir,
    mut runs: Runs,
    manifest: &str,
    answers: bool,
    check: impl FnOnce(BuildEnd<'_>) -> T,
) -> (T, usize) {
    let path = dir.path().join("cart");
    let checkout = path.join("app");
    let clone = Checkout::new(
        "app".to_owned(),
        Path::new("/nowhere/app"),
        checkout,
        "cart".to_owned(),
        "origin/main".to_owned(),
        unmade_clone(),
    );
    let mut workspace = Workspace::new("cart".parse().unwrap(), path, vec![clone]);
    let store = Store::new(dir.path().join("workspaces"));
    assert_eq!(store.create(&mut workspace).unwrap(), Created::Written);
    let asked = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&asked);
    runs.stores = SecretStores::of(move || {
        vec![Box::new(Slow {
            asked: Arc::clone(&counter),
            answers,
        })]
    });
    let manifest = Manifest::parse(manifest, Path::new("mxv.toml")).unwrap();
    let lock = runs.lock(&workspace.name).unwrap();
    let id = runs.stable_id(&lock, &store, &workspace.name).unwrap();
    if let Granting::Asks(ask) = runs.granting(&id, &workspace, &manifest, &[]).unwrap() {
        runs.grant(&ask).unwrap();
    }
    let secrets = runs.secret_granting(&id, &workspace, &manifest, &[]);
    runs.grant_secrets(&secrets.unwrap().unwrap().unwrap())
        .unwrap();
    let starting = Starting::up(&[]);
    let end = runs.build(
        &lock,
        &store,
        &mut workspace,
        &manifest,
        &starting,
        &mut Never,
    );
    (check(end.unwrap()), asked.load(Ordering::SeqCst))
}

#[test]
fn without_a_person_all_units_share_one_20_second_wait() {
    let wait = Duration::from_secs(1);
    let started = Instant::now();

    let (withheld, asked) = built(false, wait, |end| {
        let BuildEnd::Passed(passed) = end else {
            panic!("no build runs: {end:?}");
        };
        passed.withheld
    });

    let waited = started.elapsed();
    assert!(waited >= wait && waited < wait * 2, "{waited:?}");
    assert_eq!(asked, 1, "the second unit asks nobody");
    let late = SecretProblem::Unavailable {
        reason: "1Password was not unlocked within 1 second".to_owned(),
    };
    let failed: Vec<(&str, &SecretProblem)> = withheld
        .iter()
        .map(|SecretFailure { unit, problem, .. }| (unit.as_str(), problem))
        .collect();
    assert_eq!(
        failed,
        [("api", &late), ("worker", &late)],
        "the unit that the Keychain serves starts"
    );
}

#[test]
fn a_command_whose_library_sets_no_wait_waits_20_seconds() {
    let dir = tempfile::tempdir().unwrap();

    assert_eq!(Runs::new(dir.path()).unlock_wait, crate::SECRET_WAIT);
    assert_eq!(crate::SECRET_WAIT, Duration::from_secs(20));
}

#[test]
fn the_debug_text_of_passed_builds_holds_the_names_of_the_secrets_and_no_value() {
    let (text, asked) = built(true, Duration::from_secs(20), |end| {
        assert!(matches!(end, BuildEnd::Passed(_)), "{end:?}");
        format!("{end:?} {end:#?}")
    });

    assert_eq!(asked, 2);
    assert!(text.contains("TOKEN"), "the control: {text}");
    assert!(!text.contains(VALUE), "{text}");
}

#[test]
fn a_slow_gh_of_one_unit_takes_nothing_from_the_wait_of_the_next_one() {
    let bin = tempfile::tempdir().unwrap();
    // `gh` takes longer than the whole wait for the unlock.
    let gh = bin.path().join("gh");
    write(&gh, "#!/bin/sh\n/bin/sleep 1.5\necho made-up-token\n");
    std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("cart");
    let checkout = path.join("app");
    std::fs::create_dir_all(&checkout).unwrap();
    let secret = |name: &str, bind: &str| {
        format!(
            "[variables.{name}]\npurpose = \"One.\"\ntype = \"string\"\nunset = \"required\"\nshow = \"withheld\"\nsource = \"secret\"\n{bind}\n"
        )
    };
    let bound = secret(
        "TOKEN",
        "bind = { one-password = \"op://acme-staging/shop/token\" }",
    );
    write(
        checkout.join("both.toml"),
        format!("{}{bound}", secret("GH_TOKEN", "")),
    );
    write(checkout.join("token.toml"), &bound);
    let manifest = "[processes.api]\nargv = [\"true\"]\nstarmap = \"both.toml\"\n[processes.worker]\nargv = [\"true\"]\nstarmap = \"token.toml\"\n[secrets.GH_TOKEN]\nsource = \"github-login\"\n";

    let caller = CallerEnvironment::from_vars([("PATH".into(), bin.path().into())]);
    let runs = Runs::new(dir.path())
        .with_unlock_wait(Duration::from_secs(1))
        .with_caller(caller);
    let (withheld, asked) = built_in(&dir, runs, manifest, true, |end| {
        let BuildEnd::Passed(passed) = end else {
            panic!("no build runs: {end:?}");
        };
        passed.withheld
    });

    assert_eq!(withheld, Vec::<SecretFailure>::new());
    assert_eq!(asked, 2, "each unit asks 1Password");
}

#[test]
fn gh_and_aws_in_one_unit_never_shorten_its_wait_for_the_unlock() {
    let bin = tempfile::tempdir().unwrap();
    let credentials = "{\"AccessKeyId\": \"made-up-id\", \"SecretAccessKey\": \"made-up-key\"}";
    for (program, printed) in [("gh", "made-up-token"), ("aws", credentials)] {
        let path = bin.path().join(program);
        write(
            &path,
            format!("#!/bin/sh\n/bin/sleep 0.8\necho '{printed}'\n"),
        );
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let dir = tempfile::tempdir().unwrap();
    let checkout = dir.path().join("cart/app");
    std::fs::create_dir_all(&checkout).unwrap();
    let secret = |name: &str, bind: &str| {
        format!(
            "[variables.{name}]\npurpose = \"One.\"\ntype = \"string\"\nunset = \"required\"\nshow = \"withheld\"\nsource = \"secret\"\n{bind}\n"
        )
    };
    write(
        checkout.join("all.toml"),
        [
            secret("GH_TOKEN", ""),
            secret("AWS_ACCESS_KEY_ID", ""),
            secret(
                "TOKEN",
                "bind = { one-password = \"op://acme-staging/shop/token\" }",
            ),
        ]
        .concat(),
    );
    let manifest = "[processes.api]\nargv = [\"true\"]\nstarmap = \"all.toml\"\n[secrets.GH_TOKEN]\nsource = \"github-login\"\n[secrets.AWS_ACCESS_KEY_ID]\nsource = \"aws-profile\"\nprofile = \"deploy\"\n";
    let wait = Duration::from_secs(2);
    let runs =
        Runs::new(dir.path())
            .with_unlock_wait(wait)
            .with_caller(CallerEnvironment::from_vars([(
                "PATH".into(),
                bin.path().into(),
            )]));
    let started = Instant::now();

    // The store answers nothing, so it uses up exactly the time that it has.
    let (withheld, asked) = built_in(&dir, runs, manifest, false, |end| {
        let BuildEnd::Passed(passed) = end else {
            panic!("no build runs: {end:?}");
        };
        passed.withheld
    });

    let waited = started.elapsed();
    assert_eq!(asked, 1);
    assert_eq!(withheld.len(), 1);
    assert_eq!(withheld[0].variable, "TOKEN", "gh and aws answered");
    assert!(
        waited >= wait + Duration::from_millis(1600),
        "1Password had less than the whole wait: {waited:?}"
    );
}
