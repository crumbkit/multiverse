use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::time::Duration;

use super::{
    Asked, Grant, GrantPlace, GrantRequest, GrantScope, Grants, Growth, Revoked, SecretGrants,
    SecretRead, SecretRequest, grant, grant_secrets, held, path, read, read_secrets, revoke,
    secrets_path,
};
use crate::error::PhaseError;
use crate::name::AppName;
use crate::plan::Permissions;

fn app(name: &str) -> AppName {
    name.parse().unwrap()
}

fn scope() -> GrantScope {
    GrantScope::new("multiverse", [PathBuf::from("/src/multiverse")])
}

/// Reports whether `scope` has a grant file.
fn holds(state: &std::path::Path, scope: &GrantScope) -> bool {
    held(state, scope) != Revoked::default()
}

fn sandboxed(write: &[&str], connect: &[&str]) -> Grant {
    Grant::Sandboxed(Permissions {
        write: write.iter().map(|path| (*path).to_owned()).collect(),
        connect: connect.iter().map(|target| (*target).to_owned()).collect(),
        ..Permissions::default()
    })
}

fn request(entries: &[(&str, Grant)]) -> BTreeMap<AppName, GrantRequest> {
    entries
        .iter()
        .map(|(name, grant)| (app(name), GrantRequest::from(grant.clone())))
        .collect()
}

/// Returns a request of the apps `entries`, each declared by `from`.
fn request_from(from: &GrantPlace, entries: &[(&str, Grant)]) -> BTreeMap<AppName, GrantRequest> {
    entries
        .iter()
        .map(|(name, grant)| {
            (
                app(name),
                GrantRequest::new(grant.clone(), Some(from.clone())),
            )
        })
        .collect()
}

fn granted(entries: &[(&str, Grant)]) -> Grants {
    let mut grants = Grants::default();
    for (name, grant) in entries {
        grants
            .apps
            .insert(app(name), super::Entry::new(None, grant.clone()));
    }
    grants
}

const WAIT: Duration = Duration::from_secs(5);

#[test]
fn a_new_entry_a_removed_sandbox_and_a_new_unit_each_count_as_growth() {
    let grants = granted(&[
        ("api", sandboxed(&["target"], &[])),
        ("web", sandboxed(&[], &[])),
    ]);

    let growth = grants.growth(&request(&[
        ("api", sandboxed(&["target", "/tmp/cache"], &[])),
        ("web", Grant::Unsandboxed),
        ("worker", sandboxed(&[], &["store"])),
    ]));

    let apps: BTreeMap<&AppName, &Asked> = growth.apps().collect();
    let more = Permissions {
        write: BTreeSet::from(["/tmp/cache".to_owned()]),
        ..Permissions::default()
    };
    assert_eq!(apps.get(&app("api")), Some(&&Asked::More(more)));
    assert_eq!(apps.get(&app("web")), Some(&&Asked::Unsandboxed));
    assert_eq!(
        apps.get(&app("worker")),
        Some(&&Asked::New(sandboxed(&[], &["store"])))
    );
}

#[test]
fn a_smaller_or_equal_request_asks_for_nothing() {
    let grants = granted(&[("api", sandboxed(&["target", "out"], &["store"]))]);

    assert!(
        grants
            .growth(&request(&[("api", sandboxed(&["target"], &["store"]))]))
            .is_empty()
    );
    assert!(
        grants
            .growth(&request(&[(
                "api",
                sandboxed(&["target", "out"], &["store"])
            )]))
            .is_empty()
    );
}

#[test]
fn an_unsandboxed_grant_covers_every_sandboxed_request() {
    let grants = granted(&[("api", Grant::Unsandboxed)]);

    assert!(
        grants
            .growth(&request(&[("api", sandboxed(&["/anywhere"], &["store"]))]))
            .is_empty()
    );
}

#[test]
fn a_state_write_path_is_left_out_of_a_request() {
    let permissions = Permissions {
        write: BTreeSet::from(["$STATE".to_owned()]),
        ..Permissions::default()
    };

    assert_eq!(
        Grant::of(Some(&permissions)),
        Grant::Sandboxed(Permissions::default())
    );
    assert_eq!(Grant::of(None), Grant::Unsandboxed);
}

#[test]
fn a_scope_without_a_file_has_no_grants_and_asks_about_every_unit() {
    let state = tempfile::tempdir().unwrap();

    let grants = read(state.path(), &scope()).unwrap();

    assert_eq!(grants, None);
    let growth = Grants::default().growth(&request(&[("api", Grant::Unsandboxed)]));
    assert_eq!(growth.apps().count(), 1);
}

#[test]
fn a_grant_is_written_and_read_back() {
    let state = tempfile::tempdir().unwrap();
    let growth = Grants::default().growth(&request(&[
        ("api", sandboxed(&["target"], &["store"])),
        ("worker", Grant::Unsandboxed),
    ]));

    grant(state.path(), &scope(), &growth, WAIT).unwrap();

    let grants = read(state.path(), &scope()).unwrap().unwrap();
    assert_eq!(
        grants.get(&app("api")),
        Some(&sandboxed(&["target"], &["store"]))
    );
    assert_eq!(grants.get(&app("worker")), Some(&Grant::Unsandboxed));
}

#[test]
fn a_grant_never_shrinks() {
    let state = tempfile::tempdir().unwrap();
    let wide = Grants::default().growth(&request(&[("api", sandboxed(&["target"], &["store"]))]));
    grant(state.path(), &scope(), &wide, WAIT).unwrap();
    let grants = read(state.path(), &scope()).unwrap().unwrap();
    let narrower = grants.growth(&request(&[("api", sandboxed(&["out"], &[]))]));

    grant(state.path(), &scope(), &narrower, WAIT).unwrap();

    let grants = read(state.path(), &scope()).unwrap().unwrap();
    assert_eq!(
        grants.get(&app("api")),
        Some(&sandboxed(&["out", "target"], &["store"]))
    );
}

#[test]
fn two_concurrent_grants_keep_both_additions() {
    let state = tempfile::tempdir().unwrap();
    let dir = state.path().to_path_buf();
    let threads: Vec<_> = ["api", "web"]
        .into_iter()
        .map(|name| {
            let dir = dir.clone();
            std::thread::spawn(move || {
                let growth = Grants::default().growth(&request(&[(name, Grant::Unsandboxed)]));
                grant(&dir, &scope(), &growth, WAIT).unwrap();
            })
        })
        .collect();
    for thread in threads {
        thread.join().unwrap();
    }

    let grants = read(&dir, &scope()).unwrap().unwrap();
    assert_eq!(grants.get(&app("api")), Some(&Grant::Unsandboxed));
    assert_eq!(grants.get(&app("web")), Some(&Grant::Unsandboxed));
}

#[test]
fn a_corrupt_file_fails_with_its_own_code() {
    let state = tempfile::tempdir().unwrap();
    let file = path(state.path(), &scope());
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    #[expect(
        clippy::disallowed_methods,
        reason = "the test plants a corrupt grant file"
    )]
    std::fs::write(&file, "{ not json").unwrap();

    let error = read(state.path(), &scope()).unwrap_err();

    assert_eq!(error.code(), "phase::grants::unreadable");
    assert!(error.to_string().contains(&file.display().to_string()));
}

#[test]
fn a_newer_file_fails_with_its_own_code() {
    let state = tempfile::tempdir().unwrap();
    let file = path(state.path(), &scope());
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    #[expect(
        clippy::disallowed_methods,
        reason = "the test plants a grant file that a newer phase wrote"
    )]
    std::fs::write(&file, r#"{"schema":"phase/grants/v2","future":true}"#).unwrap();

    let error = read(state.path(), &scope()).unwrap_err();

    assert!(matches!(error, PhaseError::NewerGrants { .. }));
    assert_eq!(error.code(), "phase::grants::newer");
}

#[test]
fn the_file_is_named_after_the_label_and_a_hash_of_the_sorted_paths() {
    let one = GrantScope::new(
        "my repo",
        [
            PathBuf::from("/b"),
            PathBuf::from("/a"),
            PathBuf::from("/a"),
        ],
    );
    let two = GrantScope::new("my repo", [PathBuf::from("/a"), PathBuf::from("/b")]);
    let other = GrantScope::new("my repo", [PathBuf::from("/a")]);

    assert_eq!(one.stem(), two.stem());
    assert_ne!(one.stem(), other.stem());
    assert!(one.stem().starts_with("my-repo-"));
    assert_eq!(one.stem().len(), "my-repo-".len() + 16);
    assert_eq!(one.paths(), [PathBuf::from("/a"), PathBuf::from("/b")]);
}

#[test]
fn the_lines_name_each_unit_in_plain_words_and_hold_no_hash() {
    let api = Permissions {
        write: BTreeSet::from(["target".to_owned(), "$STATE".to_owned()]),
        listen: BTreeSet::from(["api".parse().unwrap()]),
        connect: BTreeSet::from(["store".to_owned()]),
        secrets: BTreeSet::from(["STRIPE_KEY".to_owned()]),
    };
    let web = Permissions {
        write: BTreeSet::from(["/tmp/cache".to_owned()]),
        ..Permissions::default()
    };
    let growth = Growth {
        apps: BTreeMap::from([
            (app("api"), Asked::New(Grant::Sandboxed(api))),
            (app("web"), Asked::More(web)),
            (app("worker"), Asked::New(Grant::Unsandboxed)),
        ]),
        places: BTreeMap::new(),
    };

    assert_eq!(
        growth.lines(),
        [
            "  api, nothing granted before:",
            "    write to \"target\" in its checkout",
            "    listen on the port api",
            "    connect to store",
            "    receive the secret STRIPE_KEY",
            "  web, more than it was granted:",
            "    write to \"/tmp/cache\"",
            "  worker, nothing granted before:",
            "    run outside the sandbox, with everything your account can reach",
        ]
    );
}

#[test]
fn a_path_with_a_quotation_mark_a_backtick_and_a_backslash_stands_escaped() {
    let path = "out\"of`print\\stock";
    let asks = Asked::New(Grant::Sandboxed(Permissions {
        write: BTreeSet::from([path.to_owned(), format!("/{path}")]),
        ..Permissions::default()
    }));
    let growth = Growth {
        apps: BTreeMap::from([(app("api"), asks)]),
        places: BTreeMap::new(),
    };
    let shown = r#"out\"of\u{60}print\\stock"#;
    assert_eq!(
        growth.lines()[1..],
        [
            format!("    write to \"/{shown}\""),
            format!("    write to \"{shown}\" in its checkout"),
        ]
    );
    assert_eq!(
        growth.sentences(),
        [format!(
            "api, nothing granted before, asks to write to \"/{shown}\" and write to \"{shown}\" in its checkout"
        )]
    );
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
fn a_secret_grant_is_written_beside_the_permission_grant_and_holds_no_value() {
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
    assert_eq!(
        file.parent(),
        path(state.path(), &scope()).parent(),
        "the secret grant sits beside the permission grant"
    );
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
    granted_both(state.path(), &scope());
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

/// Writes a permission grant and a secret grant of `scope` under `state`.
fn granted_both(state: &std::path::Path, scope: &GrantScope) {
    let growth = Grants::default().growth(&request(&[("api", Grant::Unsandboxed)]));
    grant(state, scope, &growth, WAIT).unwrap();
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
fn revoke_removes_the_permission_file_and_the_secret_file_and_reports_each() {
    let state = tempfile::tempdir().unwrap();
    granted_both(state.path(), &scope());

    let revoked = revoke(state.path(), &scope(), WAIT).unwrap();

    assert_eq!(
        revoked,
        Revoked {
            permissions: true,
            secrets: true
        }
    );
    assert_eq!(read(state.path(), &scope()).unwrap(), None);
    assert_eq!(read_secrets(state.path(), &scope()).unwrap(), None);
}

#[test]
fn revoking_a_repository_without_a_grant_writes_nothing_and_succeeds() {
    let state = tempfile::tempdir().unwrap();

    let revoked = revoke(state.path(), &scope(), WAIT).unwrap();

    assert_eq!(
        revoked,
        Revoked {
            permissions: false,
            secrets: false
        }
    );
    assert!(!state.path().join("grants").exists());
}

#[test]
fn a_revoke_that_stops_after_the_permission_file_removes_the_secret_file_on_the_next_run() {
    let state = tempfile::tempdir().unwrap();
    granted_both(state.path(), &scope());
    // The first run removed the permission file and died before the
    // secret file.
    std::fs::remove_file(path(state.path(), &scope())).unwrap();

    let revoked = revoke(state.path(), &scope(), WAIT).unwrap();

    assert_eq!(
        revoked,
        Revoked {
            permissions: false,
            secrets: true
        }
    );
    assert_eq!(read_secrets(state.path(), &scope()).unwrap(), None);
}

#[test]
fn revoke_of_one_repository_leaves_another_repositorys_grant() {
    let state = tempfile::tempdir().unwrap();
    let other = GrantScope::new("mail", [PathBuf::from("/src/mail")]);
    granted_both(state.path(), &scope());
    granted_both(state.path(), &other);

    revoke(state.path(), &scope(), WAIT).unwrap();

    assert_eq!(read(state.path(), &scope()).unwrap(), None);
    assert!(read(state.path(), &other).unwrap().is_some());
    assert!(read_secrets(state.path(), &other).unwrap().is_some());
}

#[test]
fn a_revoke_whose_lock_another_grant_holds_is_grants_busy_and_removes_nothing() {
    let state = tempfile::tempdir().unwrap();
    granted_both(state.path(), &scope());
    let stem = path(state.path(), &scope()).with_extension("lock");
    let _held = crate::record::store::take_lock(&stem, Duration::ZERO, &|| false)
        .unwrap()
        .unwrap();

    let busy = revoke(state.path(), &scope(), Duration::from_millis(20));

    assert!(
        matches!(&busy.as_ref().unwrap_err()[..], [PhaseError::GrantsBusy { path, .. }] if path == &stem),
        "{busy:?}"
    );
    assert!(read(state.path(), &scope()).unwrap().is_some());
    assert!(read_secrets(state.path(), &scope()).unwrap().is_some());
}

#[test]
fn holds_reports_a_repository_with_a_permission_grant_or_only_a_secret_grant() {
    let state = tempfile::tempdir().unwrap();
    let other = GrantScope::new("mail", [PathBuf::from("/src/mail")]);
    granted_both(state.path(), &scope());
    granted_both(state.path(), &other);
    std::fs::remove_file(path(state.path(), &other)).unwrap();

    assert!(holds(state.path(), &scope()));
    assert!(holds(state.path(), &other));
}

#[test]
fn holds_reports_no_grant_for_a_repository_without_either_file_and_writes_nothing() {
    let state = tempfile::tempdir().unwrap();
    let other = GrantScope::new("mail", [PathBuf::from("/src/mail")]);

    assert!(!holds(state.path(), &scope()));
    assert!(!state.path().join("grants").exists());
    granted_both(state.path(), &other);
    assert!(!holds(state.path(), &scope()));
}

#[test]
fn merged_growth_holds_what_either_asked_for_each_unit() {
    let grants = granted(&[("web", sandboxed(&["target"], &[]))]);
    let mut first = grants.growth(&request(&[
        ("api", sandboxed(&["out"], &[])),
        ("web", sandboxed(&["target", "cache"], &[])),
    ]));
    let second = grants.growth(&request(&[
        ("api", sandboxed(&[], &["store"])),
        ("web", Grant::Unsandboxed),
        ("worker", Grant::Unsandboxed),
    ]));

    first.merge(&second);

    let apps: BTreeMap<&AppName, &Asked> = first.apps().collect();
    assert_eq!(
        apps.get(&app("api")),
        Some(&&Asked::New(sandboxed(&["out"], &["store"])))
    );
    assert_eq!(apps.get(&app("web")), Some(&&Asked::Unsandboxed));
    assert_eq!(
        apps.get(&app("worker")),
        Some(&&Asked::New(Grant::Unsandboxed))
    );
    assert_eq!(first.unsandboxed(), 2);
}

#[test]
fn growth_that_runs_nothing_outside_the_sandbox_counts_no_unsandboxed_unit() {
    let growth = Grants::default().growth(&request(&[("api", sandboxed(&["out"], &[]))]));

    assert_eq!(growth.unsandboxed(), 0);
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
#[expect(
    clippy::disallowed_methods,
    reason = "the test reads the grant file that phase wrote"
)]
fn a_scope_without_checkout_folders_keeps_its_file_name() {
    let state = tempfile::tempdir().unwrap();
    let scope = GrantScope::new("my repo", [PathBuf::from("/a"), PathBuf::from("/b")]);
    let from = GrantPlace::Checkout(PathBuf::from("/a"));
    let growth = Grants::default().growth(&request_from(&from, &[("api", Grant::Unsandboxed)]));

    grant(state.path(), &scope, &growth, WAIT).unwrap();

    // The file name that every phase before checkout folders wrote.
    assert_eq!(scope.stem(), "my-repo-bf40d84a6186afb3");
    assert_eq!(scope.clone().with_checkouts([]).stem(), scope.stem());
    let file = state.path().join("grants/my-repo-bf40d84a6186afb3.json");
    let written: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap();
    assert_eq!(
        written,
        serde_json::json!({
            "schema": "phase/grants/v1",
            "paths": ["/a", "/b"],
            "apps": { "api": { "unsandboxed": true } },
        })
    );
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
    granted_both(state.path(), &granted_layout);
    let written: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(path(state.path(), &granted_layout)).unwrap(),
    )
    .unwrap();
    assert_eq!(
        written["checkouts"],
        serde_json::json!([
            { "source": "/src/x", "prefix": "auth" },
            { "source": "/src/y", "prefix": "web" },
        ])
    );
    assert!(read(state.path(), &granted_layout).unwrap().is_some());
    assert!(
        read_secrets(state.path(), &granted_layout)
            .unwrap()
            .is_some()
    );
    // A person or a process moves the files to the names of the other
    // layout.
    std::fs::rename(
        path(state.path(), &granted_layout),
        path(state.path(), &other_layout),
    )
    .unwrap();
    std::fs::rename(
        secrets_path(state.path(), &granted_layout),
        secrets_path(state.path(), &other_layout),
    )
    .unwrap();

    let permissions = read(state.path(), &other_layout).unwrap_err();
    let secrets = read_secrets(state.path(), &other_layout).unwrap_err();

    assert_eq!(permissions.code(), "phase::grants::unreadable");
    assert_eq!(secrets.code(), "phase::grants::unreadable");
    assert!(
        permissions.to_string().contains("other checkout folders"),
        "{permissions}"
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
    let mut requested = request_from(&x(), &[("auth-api", Grant::Unsandboxed)]);
    requested.extend(request_from(
        &GrantPlace::Workspace,
        &[("proxy", Grant::Unsandboxed)],
    ));
    let growth = Grants::default().growth(&requested);
    grant(state.path(), &scope, &growth, WAIT).unwrap();
    let asked = reads_from(&y(), &[("web-api", secret("TOKEN", "op://acme/api/token"))]);
    grant_secrets(
        state.path(),
        &scope,
        &asked,
        std::time::UNIX_EPOCH + GRANTED_AT,
        WAIT,
    )
    .unwrap();

    let written: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(path(state.path(), &scope)).unwrap())
            .unwrap();
    let secrets: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(secrets_path(state.path(), &scope)).unwrap())
            .unwrap();
    assert_eq!(
        written["apps"],
        serde_json::json!({
            "auth-api": { "unsandboxed": true, "from": { "checkout": "/src/x" } },
            "proxy": { "unsandboxed": true, "from": "workspace" },
        })
    );
    assert_eq!(
        secrets["apps"]["web-api"][0]["from"],
        serde_json::json!({ "checkout": "/src/y" })
    );
    let grants = read(state.path(), &scope).unwrap().unwrap();
    assert!(grants.growth(&requested).is_empty());
    let secret_grants = read_secrets(state.path(), &scope).unwrap().unwrap();
    assert!(secret_grants.missing(&asked).is_empty());
}

#[test]
fn a_grant_entry_covers_a_request_only_from_the_checkout_it_names() {
    let state = tempfile::tempdir().unwrap();
    let scope = layout("auth", "web");
    let growth = Grants::default().growth(&request_from(
        &x(),
        &[("auth-api", sandboxed(&["target"], &[]))],
    ));
    grant(state.path(), &scope, &growth, WAIT).unwrap();
    let grants = read(state.path(), &scope).unwrap().unwrap();

    let from_y = grants.growth(&request_from(&y(), &[("auth-api", sandboxed(&[], &[]))]));
    let from_workspace = grants.growth(&request_from(
        &GrantPlace::Workspace,
        &[("auth-api", sandboxed(&[], &[]))],
    ));
    let from_x = grants.growth(&request_from(&x(), &[("auth-api", sandboxed(&[], &[]))]));

    let asked: Vec<(&AppName, &Asked)> = from_y.apps().collect();
    assert_eq!(
        asked,
        [(&app("auth-api"), &Asked::New(sandboxed(&[], &[])))]
    );
    assert_eq!(from_workspace.apps().count(), 1);
    assert!(from_x.is_empty());
}

#[test]
fn a_grant_entry_names_the_checkout_of_the_latest_yes() {
    let state = tempfile::tempdir().unwrap();
    let scope = layout("auth", "web");
    let first = Grants::default().growth(&request_from(
        &x(),
        &[("auth-api", sandboxed(&["target"], &[]))],
    ));
    grant(state.path(), &scope, &first, WAIT).unwrap();
    let grants = read(state.path(), &scope).unwrap().unwrap();
    let second = grants.growth(&request_from(
        &y(),
        &[("auth-api", sandboxed(&["out"], &[]))],
    ));

    grant(state.path(), &scope, &second, WAIT).unwrap();

    let grants = read(state.path(), &scope).unwrap().unwrap();
    assert_eq!(
        grants.get(&app("auth-api")),
        Some(&sandboxed(&["out"], &[]))
    );
    assert!(
        grants
            .growth(&request_from(
                &y(),
                &[("auth-api", sandboxed(&["out"], &[]))]
            ))
            .is_empty()
    );
    assert_eq!(
        grants
            .growth(&request_from(
                &x(),
                &[("auth-api", sandboxed(&["target"], &[]))]
            ))
            .apps()
            .count(),
        1
    );
}

/// Plants at the grant files of `scope` under `state` a permission entry
/// and a secret entry of the app `auth-api`, each with `from` set to
/// `from`, or with no `from` when it is `None`.
#[expect(
    clippy::disallowed_methods,
    reason = "the test plants grant files by hand"
)]
fn planted(state: &std::path::Path, scope: &GrantScope, from: Option<serde_json::Value>) {
    let checkouts = serde_json::json!([
        { "source": "/src/x", "prefix": "auth" },
        { "source": "/src/y", "prefix": "web" },
    ]);
    let mut entry = serde_json::json!({ "unsandboxed": true });
    let mut secret = serde_json::json!({
        "variable": "TOKEN",
        "store": "1password",
        "reference": "op://acme/api/token",
        "granted_at": "2026-11-27T21:00:00Z",
    });
    if let Some(from) = from {
        entry["from"] = from.clone();
        secret["from"] = from;
    }
    let file = path(state, scope);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(
        &file,
        serde_json::json!({
            "schema": "phase/grants/v1",
            "paths": ["/src/x", "/src/y"],
            "checkouts": checkouts,
            "apps": { "auth-api": entry },
        })
        .to_string(),
    )
    .unwrap();
    std::fs::write(
        secrets_path(state, scope),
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

    let grants = read(state.path(), &scope).unwrap().unwrap();
    let secret_grants = read_secrets(state.path(), &scope).unwrap().unwrap();

    for from in [x(), y(), GrantPlace::Workspace] {
        assert_eq!(
            grants
                .growth(&request_from(&from, &[("auth-api", Grant::Unsandboxed)]))
                .apps()
                .count(),
            1,
            "{from:?}"
        );
        let asked = reads_from(
            &from,
            &[("auth-api", secret("TOKEN", "op://acme/api/token"))],
        );
        assert_eq!(secret_grants.missing(&asked), asked, "{from:?}");
    }
    assert_eq!(
        grants
            .growth(&request(&[("auth-api", Grant::Unsandboxed)]))
            .apps()
            .count(),
        1
    );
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

    let permissions = read(state.path(), &scope).unwrap_err();
    let secrets = read_secrets(state.path(), &scope).unwrap_err();

    assert_eq!(permissions.code(), "phase::grants::unreadable");
    assert_eq!(secrets.code(), "phase::grants::unreadable");
    assert!(
        permissions
            .to_string()
            .contains("not one of the grant's checkouts"),
        "{permissions}"
    );
}

#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test plants a grant file by hand"
)]
fn a_grant_entry_that_names_a_checkout_in_a_scope_without_checkouts_is_refused() {
    let state = tempfile::tempdir().unwrap();
    let file = path(state.path(), &scope());
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(
        &file,
        serde_json::json!({
            "schema": "phase/grants/v1",
            "paths": ["/src/multiverse"],
            "apps": { "api": { "unsandboxed": true, "from": "workspace" } },
        })
        .to_string(),
    )
    .unwrap();

    let error = read(state.path(), &scope()).unwrap_err();

    assert_eq!(error.code(), "phase::grants::unreadable");
}
