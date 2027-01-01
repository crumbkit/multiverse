use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

use super::{
    GrantPlace, GrantScope, Revoked, SecretGrants, SecretRead, SecretRequest, grant_secrets, held,
    read_secrets, revoke, secrets_path,
};
use crate::error::PhaseError;
use crate::name::AppName;

const WAIT: Duration = Duration::from_secs(5);

fn app(name: &str) -> AppName {
    name.parse().unwrap()
}

fn scope() -> GrantScope {
    GrantScope::new("multiverse", [PathBuf::from("/src/multiverse")])
}

fn holds(state: &std::path::Path, scope: &GrantScope) -> bool {
    held(state, scope) != Revoked::default()
}

fn secret(variable: &str, reference: &str) -> SecretRead {
    SecretRead::new(variable, "1password", reference)
}

fn reads(entries: &[(&str, SecretRead)]) -> BTreeMap<AppName, SecretRequest> {
    let mut reads: BTreeMap<AppName, Vec<SecretRead>> = BTreeMap::new();
    for (name, read) in entries {
        reads.entry(app(name)).or_default().push(read.clone());
    }
    reads
        .into_iter()
        .map(|(app, reads)| (app, SecretRequest::from(reads)))
        .collect()
}

/// Returns the reads `entries`, each of an app that `from` declares.
fn reads_from(
    from: &GrantPlace,
    entries: &[(&str, SecretRead)],
) -> BTreeMap<AppName, SecretRequest> {
    reads(entries)
        .into_iter()
        .map(|(app, request)| {
            (
                app,
                SecretRequest::new(request.reads().to_vec(), Some(from.clone())),
            )
        })
        .collect()
}

/// 2026-11-27T21:00:00Z, as seconds since the Unix epoch.
const GRANTED_AT: Duration = Duration::from_secs(1_795_813_200);

#[test]
fn a_scope_without_a_secret_grant_file_covers_no_secret() {
    let state = tempfile::tempdir().unwrap();

    let grants = read_secrets(state.path(), &scope()).unwrap();

    assert_eq!(grants, None);
    let missing = SecretGrants::default().missing(&reads(&[(
        "dispatcher",
        secret("CLIENT_SECRET", "op://acme-staging/auth/credential"),
    )]));
    assert_eq!(missing.len(), 1);
}

#[test]
fn a_secret_grant_is_written_and_holds_no_value() {
    let state = tempfile::tempdir().unwrap();
    let asked = reads(&[(
        "dispatcher",
        secret("CLIENT_SECRET", "op://acme-staging/auth/credential"),
    )]);

    grant_secrets(
        state.path(),
        &scope(),
        &asked,
        std::time::UNIX_EPOCH + GRANTED_AT,
        WAIT,
    )
    .unwrap();

    let file = secrets_path(state.path(), &scope());
    assert!(
        file.file_name()
            .unwrap()
            .to_string_lossy()
            .ends_with(".secrets.json")
    );
    #[expect(
        clippy::disallowed_methods,
        reason = "the test reads the grant file that the code under test wrote"
    )]
    let text = std::fs::read_to_string(&file).unwrap();
    let json: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(json["schema"], "phase/secret-grants/v1");
    assert_eq!(
        json["apps"]["dispatcher"][0],
        serde_json::json!({
            "variable": "CLIENT_SECRET",
            "store": "1password",
            "reference": "op://acme-staging/auth/credential",
            "granted_at": "2026-11-27T21:00:00Z",
        })
    );
    let grants = read_secrets(state.path(), &scope()).unwrap().unwrap();
    assert!(grants.missing(&asked).is_empty());
}

#[test]
fn a_changed_reference_asks_again_and_the_old_reference_stays_granted() {
    let state = tempfile::tempdir().unwrap();
    let old = secret("CLIENT_SECRET", "op://acme-staging/auth/credential");
    let new = secret("CLIENT_SECRET", "op://acme-staging/auth-v2/credential");
    grant_secrets(
        state.path(),
        &scope(),
        &reads(&[("dispatcher", old.clone())]),
        std::time::UNIX_EPOCH + GRANTED_AT,
        WAIT,
    )
    .unwrap();
    let grants = read_secrets(state.path(), &scope()).unwrap().unwrap();

    let missing = grants.missing(&reads(&[("dispatcher", new.clone())]));
    assert_eq!(missing, reads(&[("dispatcher", new.clone())]));
    grant_secrets(
        state.path(),
        &scope(),
        &missing,
        std::time::UNIX_EPOCH + GRANTED_AT,
        WAIT,
    )
    .unwrap();

    let grants = read_secrets(state.path(), &scope()).unwrap().unwrap();
    assert!(grants.missing(&reads(&[("dispatcher", old)])).is_empty());
    assert!(grants.missing(&reads(&[("dispatcher", new)])).is_empty());
}

#[test]
fn a_secret_grant_covers_only_the_unit_it_names() {
    let state = tempfile::tempdir().unwrap();
    let read = secret("CLIENT_SECRET", "op://acme-staging/auth/credential");
    grant_secrets(
        state.path(),
        &scope(),
        &reads(&[("dispatcher", read.clone())]),
        std::time::UNIX_EPOCH + GRANTED_AT,
        WAIT,
    )
    .unwrap();

    let grants = read_secrets(state.path(), &scope()).unwrap().unwrap();

    assert_eq!(
        grants.missing(&reads(&[("worker", read.clone())])),
        reads(&[("worker", read)])
    );
}

#[test]
fn two_concurrent_secret_grants_keep_both_additions() {
    let state = tempfile::tempdir().unwrap();
    let dir = state.path().to_path_buf();
    let threads: Vec<_> = ["api", "web"]
        .into_iter()
        .map(|name| {
            let dir = dir.clone();
            std::thread::spawn(move || {
                let asked = reads(&[(name, secret("TOKEN", "op://acme/token/credential"))]);
                grant_secrets(
                    &dir,
                    &scope(),
                    &asked,
                    std::time::UNIX_EPOCH + GRANTED_AT,
                    WAIT,
                )
                .unwrap();
            })
        })
        .collect();
    for thread in threads {
        thread.join().unwrap();
    }

    let grants = read_secrets(&dir, &scope()).unwrap().unwrap();
    let both = reads(&[
        ("api", secret("TOKEN", "op://acme/token/credential")),
        ("web", secret("TOKEN", "op://acme/token/credential")),
    ]);
    assert!(grants.missing(&both).is_empty());
}

#[test]
fn a_secret_grant_whose_lock_another_grant_holds_is_grants_busy_and_changes_nothing() {
    let state = tempfile::tempdir().unwrap();
    granted_secret(state.path(), &scope());
    let file = secrets_path(state.path(), &scope());
    #[expect(
        clippy::disallowed_methods,
        reason = "the test compares the grant file before and after the busy grant"
    )]
    let bytes = || std::fs::read(&file).unwrap();
    let before = bytes();
    let lock = file.with_extension("json.lock");
    let _held = crate::record::store::take_lock(&lock, Duration::ZERO, &|| false)
        .unwrap()
        .unwrap();

    let busy = grant_secrets(
        state.path(),
        &scope(),
        &reads(&[("web", secret("TOKEN", "op://acme/web/token"))]),
        std::time::UNIX_EPOCH + GRANTED_AT,
        Duration::from_millis(20),
    );

    assert!(
        matches!(&busy, Err(PhaseError::GrantsBusy { path, .. }) if path == &lock),
        "{busy:?}"
    );
    assert_eq!(bytes(), before);
}

#[test]
fn a_newer_secret_grant_file_fails_with_its_own_code() {
    let state = tempfile::tempdir().unwrap();
    let file = secrets_path(state.path(), &scope());
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    #[expect(
        clippy::disallowed_methods,
        reason = "the test plants a secret grant file that a newer phase wrote"
    )]
    std::fs::write(
        &file,
        r#"{"schema":"phase/secret-grants/v2","future":true}"#,
    )
    .unwrap();

    let error = read_secrets(state.path(), &scope()).unwrap_err();

    assert_eq!(error.code(), "phase::grants::newer");
}

#[test]
fn a_corrupt_secret_grant_file_fails_as_unreadable() {
    let state = tempfile::tempdir().unwrap();
    let file = secrets_path(state.path(), &scope());
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    #[expect(
        clippy::disallowed_methods,
        reason = "the test plants a corrupt secret grant file"
    )]
    std::fs::write(&file, "{ not json").unwrap();

    let error = read_secrets(state.path(), &scope()).unwrap_err();

    assert_eq!(error.code(), "phase::grants::unreadable");
}

/// Writes a secret grant of `scope` under `state`.
fn granted_secret(state: &std::path::Path, scope: &GrantScope) {
    let asked = reads(&[("api", secret("TOKEN", "op://acme/api/token"))]);
    grant_secrets(
        state,
        scope,
        &asked,
        std::time::UNIX_EPOCH + GRANTED_AT,
        WAIT,
    )
    .unwrap();
}

#[test]
fn revoke_removes_the_secret_file_and_reports_it() {
    let state = tempfile::tempdir().unwrap();
    granted_secret(state.path(), &scope());

    let revoked = revoke(state.path(), &scope(), WAIT).unwrap();

    assert_eq!(revoked, Revoked { secrets: true });
    assert_eq!(read_secrets(state.path(), &scope()).unwrap(), None);
}

#[test]
fn revoking_a_repository_without_a_grant_writes_nothing_and_succeeds() {
    let state = tempfile::tempdir().unwrap();

    let revoked = revoke(state.path(), &scope(), WAIT).unwrap();

    assert_eq!(revoked, Revoked { secrets: false });
    assert!(!state.path().join("grants").exists());
}

#[test]
fn revoke_of_one_repository_leaves_another_repositorys_grant() {
    let state = tempfile::tempdir().unwrap();
    let other = GrantScope::new("mail", [PathBuf::from("/src/mail")]);
    granted_secret(state.path(), &scope());
    granted_secret(state.path(), &other);

    revoke(state.path(), &scope(), WAIT).unwrap();

    assert_eq!(read_secrets(state.path(), &scope()).unwrap(), None);
    assert!(read_secrets(state.path(), &other).unwrap().is_some());
}

#[test]
fn a_revoke_whose_lock_another_grant_holds_is_grants_busy_and_removes_nothing() {
    let state = tempfile::tempdir().unwrap();
    granted_secret(state.path(), &scope());
    let stem = secrets_path(state.path(), &scope()).with_extension("json.lock");
    let _held = crate::record::store::take_lock(&stem, Duration::ZERO, &|| false)
        .unwrap()
        .unwrap();

    let busy = revoke(state.path(), &scope(), Duration::from_millis(20));

    assert!(
        matches!(&busy.as_ref().unwrap_err()[..], [PhaseError::GrantsBusy { path, .. }] if path == &stem),
        "{busy:?}"
    );
    assert!(read_secrets(state.path(), &scope()).unwrap().is_some());
}

#[test]
fn holds_reports_a_repository_with_a_secret_grant_and_not_one_without() {
    let state = tempfile::tempdir().unwrap();
    let other = GrantScope::new("mail", [PathBuf::from("/src/mail")]);

    assert!(!holds(state.path(), &scope()));
    assert!(!state.path().join("grants").exists());
    granted_secret(state.path(), &other);
    assert!(!holds(state.path(), &scope()));
    assert!(holds(state.path(), &other));
}

/// Returns the scope of the repositories `/src/x` and `/src/y` in a
/// workspace whose checkouts of them have the prefixes `x_prefix` and
/// `y_prefix`.
fn layout(x_prefix: &str, y_prefix: &str) -> GrantScope {
    GrantScope::new("x-y", [PathBuf::from("/src/x"), PathBuf::from("/src/y")]).with_checkouts([
        (PathBuf::from("/src/y"), y_prefix.to_owned()),
        (PathBuf::from("/src/x"), x_prefix.to_owned()),
    ])
}

#[test]
fn a_scope_with_checkout_folders_names_another_file_than_one_without() {
    let without = GrantScope::new("x-y", [PathBuf::from("/src/x"), PathBuf::from("/src/y")]);
    let auth_web = layout("auth", "web");
    let web_auth = layout("web", "auth");
    let reordered = GrantScope::new("x-y", [PathBuf::from("/src/y"), PathBuf::from("/src/x")])
        .with_checkouts([
            (PathBuf::from("/src/x"), "auth".to_owned()),
            (PathBuf::from("/src/y"), "web".to_owned()),
        ]);

    assert_ne!(auth_web.stem(), without.stem());
    assert_ne!(auth_web.stem(), web_auth.stem());
    let state = std::path::Path::new("/state");
    assert_ne!(
        secrets_path(state, &auth_web),
        secrets_path(state, &without)
    );
    assert_ne!(
        secrets_path(state, &auth_web),
        secrets_path(state, &web_auth)
    );
    assert_eq!(auth_web.stem(), reordered.stem());
    assert_eq!(auth_web, reordered);
    assert_ne!(auth_web, web_auth);
    assert_eq!(
        auth_web.checkouts(),
        [
            (PathBuf::from("/src/x"), "auth".to_owned()),
            (PathBuf::from("/src/y"), "web".to_owned()),
        ]
    );
    assert!(auth_web.stem().starts_with("x-y-"));
}

#[test]
fn a_scope_without_checkout_folders_keeps_its_file_name() {
    let scope = GrantScope::new("my repo", [PathBuf::from("/a"), PathBuf::from("/b")]);

    // The file name that every phase before checkout folders wrote.
    assert_eq!(scope.stem(), "my-repo-bf40d84a6186afb3");
    assert_eq!(scope.clone().with_checkouts([]).stem(), scope.stem());
}

#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test reads the grant file that phase wrote and moves it to another name"
)]
fn a_grant_file_of_another_folder_layout_is_refused() {
    let state = tempfile::tempdir().unwrap();
    let granted_layout = layout("auth", "web");
    let other_layout = layout("web", "auth");
    granted_secret(state.path(), &granted_layout);
    let written: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(secrets_path(state.path(), &granted_layout)).unwrap(),
    )
    .unwrap();
    assert_eq!(
        written["checkouts"],
        serde_json::json!([
            { "source": "/src/x", "prefix": "auth" },
            { "source": "/src/y", "prefix": "web" },
        ])
    );
    assert!(
        read_secrets(state.path(), &granted_layout)
            .unwrap()
            .is_some()
    );
    std::fs::rename(
        secrets_path(state.path(), &granted_layout),
        secrets_path(state.path(), &other_layout),
    )
    .unwrap();

    let secrets = read_secrets(state.path(), &other_layout).unwrap_err();

    assert_eq!(secrets.code(), "phase::grants::unreadable");
    assert!(
        secrets.to_string().contains("other checkout folders"),
        "{secrets}"
    );
}

fn x() -> GrantPlace {
    GrantPlace::Checkout(PathBuf::from("/src/x"))
}

fn y() -> GrantPlace {
    GrantPlace::Checkout(PathBuf::from("/src/y"))
}

#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test reads the grant files that phase wrote"
)]
fn a_grant_entry_names_the_checkout_of_its_app() {
    let state = tempfile::tempdir().unwrap();
    let scope = layout("auth", "web");
    let asked = reads_from(&y(), &[("web-api", secret("TOKEN", "op://acme/api/token"))]);
    grant_secrets(
        state.path(),
        &scope,
        &asked,
        std::time::UNIX_EPOCH + GRANTED_AT,
        WAIT,
    )
    .unwrap();

    let secrets: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(secrets_path(state.path(), &scope)).unwrap())
            .unwrap();
    assert_eq!(
        secrets["apps"]["web-api"][0]["from"],
        serde_json::json!({ "checkout": "/src/y" })
    );
    let secret_grants = read_secrets(state.path(), &scope).unwrap().unwrap();
    assert!(secret_grants.missing(&asked).is_empty());
}

/// Plants at the secret grant file of `scope` under `state` a secret entry
/// of the app `auth-api`, with `from` set to `from`, or with no `from` when
/// it is `None`.
#[expect(
    clippy::disallowed_methods,
    reason = "the test plants grant files by hand"
)]
fn planted(state: &std::path::Path, scope: &GrantScope, from: Option<serde_json::Value>) {
    let checkouts = serde_json::json!([
        { "source": "/src/x", "prefix": "auth" },
        { "source": "/src/y", "prefix": "web" },
    ]);
    let mut secret = serde_json::json!({
        "variable": "TOKEN",
        "store": "1password",
        "reference": "op://acme/api/token",
        "granted_at": "2026-11-27T21:00:00Z",
    });
    if let Some(from) = from {
        secret["from"] = from;
    }
    let file = secrets_path(state, scope);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(
        file,
        serde_json::json!({
            "schema": "phase/secret-grants/v1",
            "paths": ["/src/x", "/src/y"],
            "checkouts": checkouts,
            "apps": { "auth-api": [secret] },
        })
        .to_string(),
    )
    .unwrap();
}

#[test]
fn a_grant_entry_without_a_checkout_covers_nothing_in_a_scope_with_checkouts() {
    let state = tempfile::tempdir().unwrap();
    let scope = layout("auth", "web");
    planted(state.path(), &scope, None);

    let secret_grants = read_secrets(state.path(), &scope).unwrap().unwrap();

    for from in [x(), y(), GrantPlace::Workspace] {
        let asked = reads_from(
            &from,
            &[("auth-api", secret("TOKEN", "op://acme/api/token"))],
        );
        assert_eq!(secret_grants.missing(&asked), asked, "{from:?}");
    }
}

#[test]
fn a_secret_entry_covers_a_read_only_from_the_checkout_it_names() {
    let state = tempfile::tempdir().unwrap();
    let scope = layout("auth", "web");
    let read = secret("TOKEN", "op://acme/api/token");
    grant_secrets(
        state.path(),
        &scope,
        &reads_from(&x(), &[("auth-api", read.clone())]),
        std::time::UNIX_EPOCH + GRANTED_AT,
        WAIT,
    )
    .unwrap();
    let grants = read_secrets(state.path(), &scope).unwrap().unwrap();
    let from_y = reads_from(&y(), &[("auth-api", read.clone())]);

    assert!(
        grants
            .missing(&reads_from(&x(), &[("auth-api", read.clone())]))
            .is_empty()
    );
    assert_eq!(grants.missing(&from_y), from_y);
    grant_secrets(
        state.path(),
        &scope,
        &from_y,
        std::time::UNIX_EPOCH + GRANTED_AT,
        WAIT,
    )
    .unwrap();
    let grants = read_secrets(state.path(), &scope).unwrap().unwrap();
    assert!(grants.missing(&from_y).is_empty());
    assert!(
        grants
            .missing(&reads_from(&x(), &[("auth-api", read)]))
            .is_empty()
    );
}

#[test]
fn a_grant_entry_that_names_a_checkout_outside_its_scope_is_refused() {
    let state = tempfile::tempdir().unwrap();
    let scope = layout("auth", "web");
    planted(
        state.path(),
        &scope,
        Some(serde_json::json!({ "checkout": "/src/z" })),
    );

    let secrets = read_secrets(state.path(), &scope).unwrap_err();

    assert_eq!(secrets.code(), "phase::grants::unreadable");
    assert!(
        secrets
            .to_string()
            .contains("not one of the grant's checkouts"),
        "{secrets}"
    );
}

#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test plants a grant file by hand"
)]
fn a_grant_entry_that_names_a_checkout_in_a_scope_without_checkouts_is_refused() {
    let state = tempfile::tempdir().unwrap();
    let file = secrets_path(state.path(), &scope());
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(
        &file,
        serde_json::json!({
            "schema": "phase/secret-grants/v1",
            "paths": ["/src/multiverse"],
            "apps": {
                "api": [{
                    "variable": "TOKEN",
                    "store": "1password",
                    "reference": "op://acme/api/token",
                    "granted_at": "2026-11-27T21:00:00Z",
                    "from": "workspace",
                }],
            },
        })
        .to_string(),
    )
    .unwrap();

    let error = read_secrets(state.path(), &scope()).unwrap_err();

    assert_eq!(error.code(), "phase::grants::unreadable");
}

#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test creates a regular file where the grants directory belongs"
)]
fn revoking_secrets_fails_when_grants_dir_is_not_a_directory_or_inaccessible() {
    use std::os::unix::fs::PermissionsExt as _;

    // A scope with checkout metadata bypasses the legacy combined-file scan,
    // so `removal::remove_locked` must itself surface non-NotFound metadata
    // errors instead of treating `!is_dir()` as absent.
    let scope = layout("auth", "web");

    // Case 1: regular file where `grants/` belongs.
    let state = tempfile::tempdir().unwrap();
    std::fs::write(state.path().join("grants"), b"not a dir").unwrap();
    let errors = revoke(state.path(), &scope, WAIT).unwrap_err();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert_eq!(errors[0].code(), "phase::state::unwritable", "{errors:?}");

    // Case 2: parent directory lacks search permission (`PermissionDenied` on
    // `metadata(grants)`), leaving an existing secret grant unreachable.
    let blocked = tempfile::tempdir().unwrap();
    let inner = blocked.path().join("state");
    let read = secret("TOKEN", "op://acme/api/token");
    grant_secrets(
        &inner,
        &scope,
        &reads_from(&x(), &[("auth-api", read)]),
        std::time::UNIX_EPOCH + GRANTED_AT,
        WAIT,
    )
    .unwrap();
    std::fs::set_permissions(&inner, std::fs::Permissions::from_mode(0o000)).unwrap();
    let result = revoke(&inner, &scope, WAIT);
    std::fs::set_permissions(&inner, std::fs::Permissions::from_mode(0o700)).unwrap();
    let errors = result.unwrap_err();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert_eq!(errors[0].code(), "phase::state::unwritable", "{errors:?}");
    assert!(read_secrets(&inner, &scope).unwrap().is_some());
}
