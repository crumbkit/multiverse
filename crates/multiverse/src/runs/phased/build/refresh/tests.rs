//! Tests of the comparison after the builds, with a store in memory and a real
//! `sh` build. Every reference and every value is made up.

use std::io::Write;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use phase::VariableName;
use starmap::Secret;
use starmap_resolve::{Lookup, Resolver, SecretError};

use crate::manifest::Manifest;
use crate::phase_plan::secrets::SecretStores;
use crate::record::{Checkout, Workspace};
use crate::runs::{Admission, Asked, BeforeBuilds, BuildEnd, Granting, Place, Runs, Starting};
use crate::store::{Created, Store};
use crate::testing::{unmade_clone, write};

/// A store whose first read fails for a reason that is no refusal, and whose
/// later ones answer.
struct Flaky(Arc<AtomicUsize>);

impl Resolver for Flaky {
    fn resolve(&self, _: Lookup<'_>, _: Instant) -> Result<Secret, SecretError> {
        if self.0.fetch_add(1, Ordering::SeqCst) == 0 {
            let error = std::io::Error::other("network is unreachable");
            return Err(SecretError::Program(error));
        }
        Ok(Secret::new("made-up-value".to_owned()))
    }
}

/// An admission that lets the builds run at once and keeps each wait that it is
/// told of.
#[derive(Default)]
struct Told(Vec<Duration>);

/// The place of [`Told`].
struct Granted;

impl Place for Granted {
    fn variables(&self) -> Vec<(VariableName, String)> {
        Vec::new()
    }

    fn end(self: Box<Self>, _: Option<i32>) {}
}

impl Admission for Told {
    fn admit(&mut self, _: &Asked<'_>) -> Box<dyn Place> {
        Box::new(Granted)
    }

    fn output(&self) -> Box<dyn Write + Send> {
        Box::new(std::io::sink())
    }

    fn before_builds(&mut self, told: &BeforeBuilds<'_>, _: bool) {
        if let BeforeBuilds::Unlocking { wait, .. } = told {
            self.0.push(*wait);
        }
    }
}

#[test]
fn a_build_longer_than_the_wait_takes_nothing_from_a_read_after_it() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("cart");
    let checkout = path.join("app");
    std::fs::create_dir_all(&checkout).unwrap();
    let spec = "[variables.TOKEN]\npurpose = \"One.\"\ntype = \"string\"\nunset = \"required\"\nshow = \"withheld\"\nsource = \"secret\"\nbind = { one-password = \"op://acme-staging/shop/token\" }\n";
    for file in ["worker.toml", "new.toml", "api.toml"] {
        write(checkout.join(file), spec);
    }
    let clone = Checkout::new(
        "app".to_owned(),
        Path::new("/nowhere/app"),
        checkout.clone(),
        "cart".to_owned(),
        "origin/main".to_owned(),
        unmade_clone(),
    );
    let mut workspace = Workspace::new("cart".parse().unwrap(), path, vec![clone]);
    let store = Store::new(dir.path().join("workspaces"));
    assert_eq!(store.create(&mut workspace).unwrap(), Created::Written);
    let wait = Duration::from_secs(2);
    let mut runs = Runs::new(dir.path()).with_unlock_wait(wait);
    let asked = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&asked);
    runs.stores = SecretStores::of(move || vec![Box::new(Flaky(Arc::clone(&counter)))]);
    let manifest = "[processes.api]\nargv = [\"true\"]\nstarmap = \"api.toml\"\nbuild = [\"sh\", \"-c\", \"sleep 2.2; cp new.toml api.toml\"]\n[processes.worker]\nargv = [\"true\"]\nstarmap = \"worker.toml\"\n";
    let manifest = Manifest::parse(manifest, Path::new("mxv.toml")).unwrap();
    let lock = runs.lock(&workspace.name).unwrap();
    let id = runs.stable_id(&lock, &store, &workspace.name).unwrap();
    if let Granting::Asks(ask) = runs.granting(&id, &workspace, &manifest, &[]).unwrap() {
        runs.grant(&ask).unwrap();
    }
    let secrets = runs.secret_granting(&id, &workspace, &manifest, &[]);
    runs.grant_secrets(&secrets.unwrap().unwrap().unwrap())
        .unwrap();
    // `api` declares no secret until its build writes the approved one.
    write(checkout.join("api.toml"), "");
    let starting = Starting::up(&[]);
    let mut told = Told::default();
    let end = runs.build(
        &lock,
        &store,
        &mut workspace,
        &manifest,
        &starting,
        &mut told,
    );
    let BuildEnd::Passed(mut passed) = end.unwrap() else {
        panic!("the build passes");
    };

    runs.refresh_secrets(
        &mut passed,
        &store,
        &mut workspace,
        &manifest,
        &starting,
        &mut told,
    )
    .unwrap();

    let almost = wait - Duration::from_millis(500);
    assert_eq!(told.0.len(), 2, "{:?}", told.0);
    assert!(
        told.0.iter().all(|told| *told > almost),
        "both reads have the whole wait: {:?}",
        told.0
    );
    let withheld: Vec<&str> = passed
        .withheld
        .iter()
        .map(|one| one.consumer.entry())
        .collect();
    assert_eq!(withheld, ["worker"]);
    assert_eq!(passed.secrets.values.of(&"api".parse().unwrap()).len(), 1);
    assert_eq!(asked.load(Ordering::SeqCst), 2);
}
