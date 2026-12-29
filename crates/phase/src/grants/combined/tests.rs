use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::error::PhaseError;
use crate::grants::{
    Grant, GrantPlace, GrantRequest, GrantScope, Grants, Growth, Revoked, SecretGrants, SecretRead,
    SecretRequest, grant, grant_secrets, granted, held, path, revoke, secrets_granted,
    secrets_path,
};
use crate::name::AppName;
use crate::plan::Permissions;

const WAIT: Duration = Duration::from_secs(5);

fn app(name: &str) -> AppName {
    name.parse().unwrap()
}

/// Returns the scope of the one repository `/src/<name>`.
fn one(name: &str) -> GrantScope {
    GrantScope::new(name, [Path::new("/src").join(name)])
}

/// Returns the place of the repository `/src/<name>`.
fn from(name: &str) -> GrantPlace {
    GrantPlace::Checkout(Path::new("/src").join(name))
}

/// Returns the scope of a workspace whose checkouts are of the repositories and
/// have the prefixes that `checkouts` pairs.
fn several(checkouts: &[(&str, &str)]) -> GrantScope {
    let source = |name: &str| Path::new("/src").join(name);
    let paths = checkouts.iter().map(|(name, _)| source(name));
    GrantScope::new("old", paths).with_checkouts(
        checkouts
            .iter()
            .map(|(name, prefix)| (source(name), (*prefix).to_owned())),
    )
}

/// Returns the permission to write `paths`.
fn writes(paths: &[&str]) -> Grant {
    Grant::Sandboxed(Permissions {
        write: paths.iter().map(|path| (*path).to_owned()).collect(),
        ..Permissions::default()
    })
}

/// Returns what `name` asks for beyond nothing, as `place` declares it.
fn asks(name: &str, place: Option<&GrantPlace>, asked: Grant) -> Growth {
    let request = GrantRequest::new(asked, place.cloned());
    Grants::default().growth(&BTreeMap::from([(app(name), request)]))
}

/// Writes a yes for `name` of `place` into the file of `scope`.
fn plant(state: &Path, scope: &GrantScope, name: &str, place: &GrantPlace, asked: Grant) {
    grant(state, scope, &asks(name, Some(place), asked), WAIT).unwrap();
}

fn token() -> SecretRead {
    SecretRead::new("TOKEN", "1password", "op://acme/api/token")
}

/// Returns the read of [`token`] by `name`.
fn reads(name: &str, place: Option<&GrantPlace>) -> BTreeMap<AppName, SecretRequest> {
    BTreeMap::from([(app(name), SecretRequest::new(vec![token()], place.cloned()))])
}

/// Writes a yes for the read of [`token`] by `name` of `place`.
fn plant_secret(state: &Path, scope: &GrantScope, name: &str, place: &GrantPlace) {
    let asked = reads(name, Some(place));
    grant_secrets(state, scope, &asked, SystemTime::UNIX_EPOCH, WAIT).unwrap();
}

/// Reports whether `scope` has a grant file.
fn holds(state: &Path, scope: &GrantScope) -> bool {
    held(state, scope) != Revoked::default()
}

/// Reports whether the approvals of `scope` cover the unsandboxed app `name`.
fn covers(state: &Path, scope: &GrantScope, name: &str) -> bool {
    let grants = granted(state, scope).unwrap().unwrap_or_default();
    let request = BTreeMap::from([(app(name), GrantRequest::from(Grant::Unsandboxed))]);
    grants.growth(&request).is_empty()
}

/// Reports whether the approvals of `scope` cover the read of [`token`] by
/// `name`.
fn covers_secret(state: &Path, scope: &GrantScope, name: &str) -> bool {
    let grants = secrets_granted(state, scope).unwrap().unwrap_or_default();
    grants.missing(&reads(name, None)).is_empty()
}

#[test]
fn an_old_entry_covers_its_own_repository_under_the_repositorys_name_and_no_other() {
    let state = tempfile::tempdir().unwrap();
    let state = state.path();
    let old = several(&[("shop", "store"), ("billing", "billing")]);
    plant(state, &old, "store-api", &from("shop"), Grant::Unsandboxed);
    plant_secret(state, &old, "store-api", &from("shop"));

    assert!(covers(state, &one("shop"), "api"));
    assert!(covers_secret(state, &one("shop"), "api"));
    for (repository, name) in [
        ("billing", "api"),
        ("billing", "store-api"),
        ("shop", "store-api"),
        ("search", "api"),
    ] {
        assert!(
            !covers(state, &one(repository), name),
            "{repository} {name}"
        );
        assert!(
            !covers_secret(state, &one(repository), name),
            "{repository} {name}"
        );
    }
}

#[test]
fn an_old_entry_covers_nothing_when_two_prefixes_of_its_repository_fit_or_none_does() {
    let state = tempfile::tempdir().unwrap();
    let state = state.path();
    let old = several(&[("shop", "shop"), ("shop", "shop-api")]);
    for name in ["shop-api-web", "shop-web", "other", "shopfront"] {
        plant(state, &old, name, &from("shop"), Grant::Unsandboxed);
        plant_secret(state, &old, name, &from("shop"));
    }

    // `shop-api-web` is `api-web` of one checkout or `web` of the other, and
    // `shop-web` can only be `web`.
    let shop = granted(state, &one("shop")).unwrap().unwrap();
    let secrets = secrets_granted(state, &one("shop")).unwrap().unwrap();
    let names: Vec<&str> = shop.apps.keys().map(AppName::as_str).collect();
    assert_eq!(names, ["web"]);
    let names: Vec<&str> = secrets.apps.keys().map(AppName::as_str).collect();
    assert_eq!(names, ["web"]);

    let state = tempfile::tempdir().unwrap();
    plant(
        state.path(),
        &old,
        "shop-api-web",
        &from("shop"),
        Grant::Unsandboxed,
    );
    assert_eq!(granted(state.path(), &one("shop")).unwrap(), None);
}

#[test]
fn an_old_entry_of_a_task_keeps_its_name_and_never_covers_an_app() {
    let state = tempfile::tempdir().unwrap();
    let state = state.path();
    // The folder `mxv` has a prefix that fits the name of every task's entry.
    let old = several(&[("tools", "mxv"), ("shop", "shop")]);
    plant_secret(state, &old, "mxv-task-report", &from("tools"));

    assert!(covers_secret(state, &one("tools"), "mxv-task-report"));
    assert!(!covers_secret(state, &one("tools"), "task-report"));
    assert!(!covers_secret(state, &one("shop"), "mxv-task-report"));
}

#[test]
fn an_old_entry_of_the_workspace_manifest_counts_only_when_its_combination_is_given() {
    let state = tempfile::tempdir().unwrap();
    let state = state.path();
    let old = several(&[("shop", "shop"), ("billing", "billing")]);
    plant(
        state,
        &old,
        "web",
        &GrantPlace::Workspace,
        Grant::Unsandboxed,
    );
    plant_secret(state, &old, "web", &GrantPlace::Workspace);
    plant(state, &old, "shop-api", &from("shop"), Grant::Unsandboxed);

    assert!(!covers(state, &one("shop"), "web"));
    assert!(!covers_secret(state, &one("shop"), "web"));

    let request = |name| BTreeMap::from([(app(name), GrantRequest::from(Grant::Unsandboxed))]);
    let combined = granted(state, &old).unwrap().unwrap();
    let shop = granted(state, &one("shop")).unwrap().unwrap();
    let web = shop.with_workspace_entry(&app("web"), &combined);
    assert!(web.growth(&request("web")).is_empty());
    // An entry of a checkout is no entry of the workspace manifest.
    let api = Grants::default().with_workspace_entry(&app("shop-api"), &combined);
    assert!(!api.growth(&request("shop-api")).is_empty());

    let combined = secrets_granted(state, &old).unwrap().unwrap();
    let web = SecretGrants::default().with_workspace_entry(&app("web"), &combined);
    assert!(web.missing(&reads("web", None)).is_empty());
}

#[test]
fn an_old_entry_and_the_repositorys_own_file_count_together_and_growth_names_the_rest() {
    let state = tempfile::tempdir().unwrap();
    let state = state.path();
    let old = several(&[("shop", "shop"), ("billing", "billing")]);
    plant(state, &old, "shop-api", &from("shop"), writes(&["data"]));
    let shop = one("shop");
    grant(state, &shop, &asks("api", None, writes(&["cache"])), WAIT).unwrap();

    let grants = granted(state, &shop).unwrap().unwrap();
    let asked = writes(&["cache", "data", "logs"]);
    let growth = grants.growth(&BTreeMap::from([(app("api"), GrantRequest::from(asked))]));

    assert_eq!(
        growth.sentences(),
        ["api, more than it was granted, asks to write to \"logs\" in its checkout"]
    );
}

#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test plants grant files by hand"
)]
fn an_old_file_that_is_damaged_renamed_or_names_no_checkout_covers_nothing_and_fails_nothing() {
    let state = tempfile::tempdir().unwrap();
    let state = state.path();
    let old = several(&[("shop", "shop"), ("billing", "billing")]);
    plant(state, &old, "shop-api", &from("shop"), Grant::Unsandboxed);
    plant_secret(state, &old, "shop-api", &from("shop"));
    let shop = one("shop");
    let web = asks("web", None, Grant::Unsandboxed);
    grant(state, &shop, &web, WAIT).unwrap();
    let text = fs::read_to_string(path(state, &old)).unwrap();

    let copied = several(&[("shop", "shop"), ("search", "search")]);
    fs::rename(path(state, &old), path(state, &copied)).unwrap();
    assert!(!covers(state, &shop, "api"), "a renamed file");
    fs::remove_file(path(state, &copied)).unwrap();

    let plain = text.replace("\"from\"", "\"form\"");
    for damaged in ["{", "[]", "", &text.replace("/v1", "/v9"), &plain] {
        fs::write(path(state, &old), damaged).unwrap();
        fs::write(secrets_path(state, &old), damaged).unwrap();
        assert!(!covers(state, &shop, "api"), "{damaged}");
        assert!(!covers_secret(state, &shop, "api"), "{damaged}");
        assert!(covers(state, &shop, "web"), "{damaged}");
    }

    let mut without: serde_json::Value = serde_json::from_str(&text).unwrap();
    without["apps"]["shop-api"]
        .as_object_mut()
        .unwrap()
        .remove("from");
    fs::write(path(state, &old), without.to_string()).unwrap();
    assert!(!covers(state, &shop, "api"), "an entry without a checkout");
}

#[test]
fn a_revoke_of_one_repository_removes_each_old_file_that_names_it_and_no_other() {
    let state = tempfile::tempdir().unwrap();
    let state = state.path();
    let first = several(&[("shop", "shop"), ("billing", "billing")]);
    let second = several(&[("shop", "store"), ("search", "search")]);
    let other = several(&[("billing", "billing"), ("search", "search")]);
    // An mxv before folders were recorded wrote no checkouts.
    let before = GrantScope::new(
        "old",
        [PathBuf::from("/src/shop"), PathBuf::from("/src/zoo")],
    );
    plant(state, &first, "shop-api", &from("shop"), Grant::Unsandboxed);
    plant_secret(state, &second, "store-api", &from("shop"));
    plant(
        state,
        &other,
        "billing-api",
        &from("billing"),
        Grant::Unsandboxed,
    );
    grant(state, &before, &asks("api", None, Grant::Unsandboxed), WAIT).unwrap();
    grant(
        state,
        &one("shop"),
        &asks("web", None, Grant::Unsandboxed),
        WAIT,
    )
    .unwrap();

    let revoked = revoke(state, &one("shop"), WAIT).unwrap();

    assert!(revoked.permissions && revoked.secrets);
    assert!(!holds(state, &one("shop")));
    for scope in [&first, &second, &before] {
        assert!(!holds(state, scope), "{scope:?}");
    }
    assert!(!covers(state, &one("shop"), "api"));
    assert!(!covers_secret(state, &one("shop"), "api"));
    assert!(covers(state, &one("billing"), "api"));
}

#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test holds the lock that another process would hold"
)]
fn a_revoke_that_stopped_after_the_old_file_still_holds_and_the_next_one_finishes() {
    let state = tempfile::tempdir().unwrap();
    let state = state.path();
    let old = several(&[("shop", "shop"), ("billing", "billing")]);
    let shop = one("shop");
    plant(state, &old, "shop-api", &from("shop"), Grant::Unsandboxed);
    grant(state, &shop, &asks("api", None, Grant::Unsandboxed), WAIT).unwrap();
    let lock = path(state, &shop).with_extension("lock");
    let lock = fs::File::open(lock).unwrap();
    lock.lock().unwrap();

    let stopped = revoke(state, &shop, Duration::from_millis(50));

    assert!(
        matches!(
            &stopped.as_ref().unwrap_err()[..],
            [PhaseError::GrantsBusy { .. }]
        ),
        "{stopped:?}"
    );
    assert!(!holds(state, &old), "the old file goes first");
    assert!(holds(state, &shop));
    drop(lock);
    assert!(revoke(state, &shop, WAIT).unwrap().permissions);
    assert!(!holds(state, &shop));
    assert!(!covers(state, &shop, "api"));
}

#[test]
fn an_old_file_alone_makes_its_repository_hold_a_grant() {
    let state = tempfile::tempdir().unwrap();
    let state = state.path();
    let old = several(&[("shop", "shop"), ("billing", "billing")]);
    assert!(!holds(state, &one("shop")));
    plant_secret(state, &old, "shop-api", &from("shop"));

    for repository in ["shop", "billing"] {
        let found = held(state, &one(repository));
        assert!(found.secrets && !found.permissions, "{repository}");
    }
    assert!(!holds(state, &one("search")));
}

#[test]
fn a_revoke_beside_a_file_that_cannot_be_opened_removes_the_others_and_fails() {
    let state = tempfile::tempdir().unwrap();
    let state = state.path();
    let shop = one("shop");
    let old = several(&[("shop", "shop"), ("billing", "billing")]);
    plant(state, &old, "shop-web", &from("shop"), Grant::Unsandboxed);
    grant(state, &shop, &asks("api", None, Grant::Unsandboxed), WAIT).unwrap();
    grant_secrets(
        state,
        &shop,
        &reads("api", None),
        SystemTime::UNIX_EPOCH,
        WAIT,
    )
    .unwrap();
    let unopened = path(state, &shop).with_file_name("x.json");
    fs::create_dir(&unopened).unwrap();

    let failure = revoke(state, &shop, WAIT).unwrap_err();

    assert!(
        matches!(&failure[..], [PhaseError::GrantsUnreadable { path, .. }] if *path == unopened),
        "{failure:?}"
    );
    assert!(!path(state, &old).exists());
    assert!(!path(state, &shop).exists());
    assert!(!secrets_path(state, &shop).exists());
    assert!(holds(state, &shop), "the unopened file may be of the shop");
}

#[test]
fn a_revoke_of_a_repository_whose_own_files_cannot_be_opened_removes_them_and_succeeds() {
    let state = tempfile::tempdir().unwrap();
    let state = state.path();
    let shop = one("shop");
    grant(state, &shop, &asks("api", None, Grant::Unsandboxed), WAIT).unwrap();
    let read = reads("api", None);
    grant_secrets(state, &shop, &read, SystemTime::UNIX_EPOCH, WAIT).unwrap();
    for own in [path(state, &shop), secrets_path(state, &shop)] {
        fs::set_permissions(&own, fs::Permissions::from_mode(0o000)).unwrap();
    }

    let revoked = revoke(state, &shop, WAIT).unwrap();

    assert!(revoked.permissions && revoked.secrets, "{revoked:?}");
    assert!(!path(state, &shop).exists());
    assert!(!secrets_path(state, &shop).exists());
    assert!(!holds(state, &shop));
}

#[test]
fn a_revoke_that_cannot_remove_the_repositorys_own_file_fails() {
    let state = tempfile::tempdir().unwrap();
    let state = state.path();
    let shop = one("shop");
    let own = path(state, &shop);
    fs::create_dir_all(&own).unwrap();

    let failure = format!("{:?}", revoke(state, &shop, WAIT).unwrap_err());

    assert!(failure.contains("StateUnwritable"), "{failure}");
    assert!(!failure.contains("GrantsUnreadable"), "{failure}");
    assert!(holds(state, &shop));
}

#[test]
fn a_revoke_that_cannot_remove_one_file_removes_the_later_ones_and_fails() {
    let state = tempfile::tempdir().unwrap();
    let state = state.path();
    let shop = one("shop");
    let old = several(&[("shop", "shop"), ("billing", "billing")]);
    plant(state, &old, "shop-web", &from("shop"), Grant::Unsandboxed);
    grant(state, &shop, &asks("api", None, Grant::Unsandboxed), WAIT).unwrap();
    grant_secrets(
        state,
        &shop,
        &reads("api", None),
        SystemTime::UNIX_EPOCH,
        WAIT,
    )
    .unwrap();
    let lock = path(state, &old).with_extension("lock");
    fs::remove_file(&lock).unwrap();
    fs::create_dir(&lock).unwrap();

    let failure = revoke(state, &shop, WAIT).unwrap_err();

    assert!(
        matches!(&failure[..], [PhaseError::StateUnwritable { path, .. }] if *path == lock),
        "{failure:?}"
    );
    assert!(path(state, &old).exists());
    assert!(!path(state, &shop).exists());
    assert!(!secrets_path(state, &shop).exists());
}

#[test]
fn a_yes_after_a_revoke_holds_only_what_its_question_named() {
    let state = tempfile::tempdir().unwrap();
    let state = state.path();
    let old = several(&[("shop", "shop"), ("billing", "billing")]);
    let shop = one("shop");
    plant(state, &old, "shop-api", &from("shop"), writes(&["data"]));
    plant_secret(state, &old, "shop-api", &from("shop"));
    let asked = writes(&["data", "logs"]);
    let request = BTreeMap::from([(app("api"), GrantRequest::from(asked))]);
    let question = granted(state, &shop).unwrap().unwrap().growth(&request);

    revoke(state, &shop, WAIT).unwrap();
    grant(state, &shop, &question, WAIT).unwrap();

    let grants = granted(state, &shop).unwrap().unwrap();
    assert_eq!(grants.get(&app("api")), Some(&writes(&["logs"])));
    assert!(!covers_secret(state, &shop, "api"));
}

// Without the sandbox, serde_json writes the keys of an entry in another order,
// as that build of 0.27.0 did. mxv is always built with it.
#[cfg(feature = "sandbox")]
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test reads the files that the code under test writes"
)]
fn the_file_of_one_repository_is_byte_for_byte_what_the_last_version_wrote() {
    let state = tempfile::tempdir().unwrap();
    let state = state.path();
    // An old file beside it changes nothing in what a yes writes.
    let old = several(&[("shop", "shop"), ("billing", "billing")]);
    plant(state, &old, "shop-web", &from("shop"), Grant::Unsandboxed);
    plant_secret(state, &old, "shop-web", &from("shop"));
    let shop = one("shop");
    grant(state, &shop, &asks("api", None, writes(&["data"])), WAIT).unwrap();
    let asked = reads("api", None);
    grant_secrets(state, &shop, &asked, SystemTime::UNIX_EPOCH, WAIT).unwrap();

    assert_eq!(
        path(state, &shop).file_name().unwrap(),
        SHOP_FILE,
        "the name of the file"
    );
    let text = |file: PathBuf| fs::read_to_string(file).unwrap();
    assert_eq!(text(path(state, &shop)), SHOP_PERMISSIONS);
    assert_eq!(text(secrets_path(state, &shop)), SHOP_SECRETS);
}

/// The name of the file of the repository `/src/shop`, as mxv 0.27.0 gave it.
#[cfg(feature = "sandbox")]
const SHOP_FILE: &str = "shop-fc23538a3106e401.json";

/// The permission grant of the test above, as mxv 0.27.0 wrote it.
#[cfg(feature = "sandbox")]
const SHOP_PERMISSIONS: &str = r#"{
  "schema": "phase/grants/v1",
  "paths": [
    "/src/shop"
  ],
  "apps": {
    "api": {
      "write": [
        "data"
      ],
      "listen": [],
      "connect": [],
      "secrets": []
    }
  }
}
"#;

/// The secret grant of the test above, as mxv 0.27.0 wrote it.
#[cfg(feature = "sandbox")]
const SHOP_SECRETS: &str = r#"{
  "schema": "phase/secret-grants/v1",
  "paths": [
    "/src/shop"
  ],
  "apps": {
    "api": [
      {
        "variable": "TOKEN",
        "store": "1password",
        "reference": "op://acme/api/token",
        "granted_at": "1970-01-01T00:00:00Z"
      }
    ]
  }
}
"#;
