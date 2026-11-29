#![expect(clippy::disallowed_methods, reason = "the tests read the real clock")]

use std::path::Path;
use std::time::{Duration, Instant};

use starmap::{ByteCount, Encoding, Name, Secret};
use starmap_resolve::{AppName, Lookup, Resolver as _, SecretError, Slot, WorkspaceName};

use super::ScratchKeychain;

fn workspace(label: &str) -> WorkspaceName {
    WorkspaceName::from(&AppName::of_dir(Path::new(label)))
}

fn deadline() -> Instant {
    Instant::now() + Duration::from_secs(5)
}

#[test]
fn a_saved_secret_is_read_back_from_the_directory_and_forgotten_with_its_workspace() {
    let dir = tempfile::tempdir().unwrap();
    let keychain = ScratchKeychain::new(dir.path());
    let (saving, kept) = (workspace("mxv-acme-save"), workspace("mxv-acme-kept"));
    let app = AppName::of_dir(Path::new("dispatcher"));
    let token: Name = "ACME_TOKEN".parse().unwrap();
    let lookup = Lookup::Saved {
        slot: Slot::new(&saving, &app, &token),
    };
    let other = Lookup::Saved {
        slot: Slot::new(&kept, &app, &token),
    };

    assert!(matches!(
        keychain.resolve(lookup, deadline()),
        Err(SecretError::NotFound)
    ));
    keychain
        .save(
            lookup,
            &Secret::new("acme-fake-value".to_owned()),
            deadline(),
        )
        .unwrap();
    keychain
        .save(
            other,
            &Secret::new("acme-other-value".to_owned()),
            deadline(),
        )
        .unwrap();
    assert_eq!(
        keychain.resolve(lookup, deadline()).unwrap().expose(),
        "acme-fake-value"
    );
    assert!(
        dir.path()
            .join("starmap.mxv-acme-save/dispatcher/ACME_TOKEN")
            .is_file()
    );

    assert_eq!(keychain.forget(&saving).unwrap(), 1);
    assert_eq!(keychain.forget(&saving).unwrap(), 0);
    assert!(matches!(
        keychain.resolve(lookup, deadline()),
        Err(SecretError::NotFound)
    ));
    assert_eq!(
        keychain.resolve(other, deadline()).unwrap().expose(),
        "acme-other-value"
    );
}

#[test]
fn a_generated_lookup_is_unsupported_and_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let keychain = ScratchKeychain::new(dir.path());
    let space = workspace("mxv-acme-generated");
    let app = AppName::of_dir(Path::new("dispatcher"));
    let key: Name = "ACME_SESSION_KEY".parse().unwrap();
    let lookup = Lookup::Generated {
        slot: Slot::new(&space, &app, &key),
        bytes: ByteCount::DEFAULT,
        encoding: Encoding::Base64Url,
    };

    assert!(matches!(
        keychain.resolve(lookup, deadline()),
        Err(SecretError::Unsupported)
    ));
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}
