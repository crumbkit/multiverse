//! Tests of the wait that the units of one command share, with a store in
//! memory. Every reference and every value is made up.

#![expect(
    clippy::disallowed_methods,
    reason = "the tests write a checkout and measure a wait"
)]

use std::io::Write;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use starmap::Secret;
use starmap_resolve::{Lookup, Resolver, SecretError};

use crate::manifest::Manifest;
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
    let mut runs = Runs::new(dir.path()).with_unlock_wait(wait);
    let counter = Arc::clone(&asked);
    runs.stores = SecretStores::of(move || {
        vec![Box::new(Slow {
            asked: Arc::clone(&counter),
            answers,
        })]
    });
    let manifest = Manifest::parse(MANIFEST, Path::new("mxv.toml")).unwrap();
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
