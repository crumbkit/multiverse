#![expect(
    clippy::disallowed_methods,
    reason = "the tests delete and overwrite the secret file as a person would"
)]

use std::fs;
use std::os::unix::fs::PermissionsExt as _;

use hmac::{Hmac, KeyInit as _, Mac as _};
use secrecy::ExposeSecret;

use super::{SECRET_FILE, ServiceData, ServiceSecret};

fn data() -> (tempfile::TempDir, ServiceData) {
    let dir = tempfile::tempdir().unwrap();
    let data = ServiceData::at(dir.path().join("services").join("id-1"));
    (dir, data)
}

#[test]
fn a_workspace_has_no_secret_before_its_first_up() {
    let (_dir, data) = data();
    assert!(data.secret().unwrap().is_none());
}

#[test]
fn the_first_secret_is_written_with_mode_0600_and_read_back_the_same() {
    let (_dir, data) = data();
    let made = data.ensure_secret().unwrap();
    let mode = fs::metadata(data.dir().join(SECRET_FILE))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
    let dir_mode = fs::metadata(data.dir()).unwrap().permissions().mode();
    assert_eq!(dir_mode & 0o777, 0o700);
    assert_eq!(data.secret().unwrap().as_ref(), Some(&made));
    assert_eq!(data.ensure_secret().unwrap(), made);
}

#[test]
fn a_lost_secret_is_replaced_by_a_new_one() {
    let (_dir, data) = data();
    let first = data.ensure_secret().unwrap();
    fs::remove_file(data.dir().join(SECRET_FILE)).unwrap();
    let second = data.ensure_secret().unwrap();
    assert_ne!(first, second);
}

#[test]
fn a_secret_file_that_holds_no_secret_is_replaced_and_one_that_does_is_kept() {
    let (_dir, data) = data();
    let kept = data.ensure_secret().unwrap();
    fs::write(data.dir().join(SECRET_FILE), "not hex\n").unwrap();
    assert!(data.secret().unwrap().is_none());
    let replaced = data.ensure_secret().unwrap();
    assert_ne!(replaced, kept);
    assert_eq!(data.secret().unwrap(), Some(replaced));
}

#[test]
fn a_password_is_hex_hmac_sha256_of_the_secret_and_the_role() {
    let bytes = [7_u8; 32];
    let secret = ServiceSecret::from_bytes(bytes);
    let mut mac = Hmac::<sha2::Sha256>::new_from_slice(&bytes).unwrap();
    mac.update(b"web");
    let expected: String = mac
        .finalize()
        .into_bytes()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    assert_eq!(secret.password("web"), expected.as_str());
    assert_ne!(secret.password("worker"), expected.as_str());
}

#[test]
fn a_secret_shows_none_of_its_bytes_in_debug() {
    let secret = ServiceSecret::from_bytes([0xab; 32]);
    assert_eq!(format!("{secret:?}"), "ServiceSecret(<redacted>)");
}

#[test]
fn the_cluster_lives_in_postgres_and_initdb_writes_postgres_init_beside_it() {
    let (_dir, data) = data();
    assert_eq!(data.postgres(), data.dir().join("postgres"));
    assert_eq!(data.postgres_init(), data.dir().join("postgres.init"));
}

#[test]
fn the_redis_directory_is_made_unwritable_inside_the_service_data_on_every_up() {
    let (_dir, data) = data();
    assert!(!data.redis().exists());
    let made = data.ensure_redis().unwrap();
    assert_eq!(made, data.dir().join("redis"));
    let mode = |path: &std::path::Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&made), 0o500);
    assert_eq!(mode(data.dir()), 0o700);
    assert!(fs::write(made.join("dump.rdb"), "snapshot").is_err());
    fs::set_permissions(&made, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(data.ensure_redis().unwrap(), made);
    assert_eq!(mode(&made), 0o500);
}

#[test]
fn the_fingerprint_reveals_neither_the_secret_nor_a_password_and_changes_with_the_secret() {
    let (_dir, data) = data();
    let first = data.ensure_secret().unwrap();
    let fingerprint = first.fingerprint();
    assert_eq!(fingerprint.len(), 64);
    assert_ne!(fingerprint, first.hex().expose_secret());
    for role in ["mxv-admin", "mxv-task", "web", "mxv-db-db"] {
        assert_ne!(fingerprint, first.password(role).expose_secret(), "{role}");
    }
    assert_eq!(data.secret().unwrap().unwrap().fingerprint(), fingerprint);
    fs::remove_file(data.dir().join(SECRET_FILE)).unwrap();
    let second = data.ensure_secret().unwrap();
    assert_ne!(second.fingerprint(), fingerprint);
}

#[test]
fn service_data_names_only_the_database_servers_whose_data_it_holds() {
    let (_dir, data) = data();
    data.ensure_redis().unwrap();
    data.ensure_aws().unwrap();
    assert_eq!(data.database_servers(), None);
    fs::create_dir_all(data.mysql()).unwrap();
    assert_eq!(data.database_servers(), Some("MySQL"));
    fs::create_dir_all(data.postgres()).unwrap();
    assert_eq!(data.database_servers(), Some("PostgreSQL and MySQL"));
    fs::remove_dir(data.mysql()).unwrap();
    assert_eq!(data.database_servers(), Some("PostgreSQL"));
}

#[test]
fn floci_gets_private_state_and_temporary_directories_inside_the_service_data() {
    let (_dir, data) = data();
    assert!(!data.aws().exists());
    let made = data.ensure_aws().unwrap();
    assert_eq!(made, data.dir().join("aws"));
    let mode = |path: &std::path::Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(data.dir()), 0o700);
    assert_eq!(mode(&made), 0o700);
    assert_eq!(mode(&made.join("tmp")), 0o700);
    assert_eq!(mode(&made.join("state")), 0o700);
    assert_eq!(data.ensure_aws().unwrap(), made);
}

#[test]
fn a_symbolic_link_in_place_of_a_folder_of_floci_is_refused_and_its_target_keeps_its_mode() {
    let (_dir, data) = data();
    let made = data.ensure_aws().unwrap();
    let other = tempfile::tempdir().unwrap();
    let mode = || fs::metadata(other.path()).unwrap().permissions().mode() & 0o777;
    fs::set_permissions(other.path(), fs::Permissions::from_mode(0o755)).unwrap();
    for place in [made.join("state"), made.join("tmp"), made.clone()] {
        fs::remove_dir_all(&place).unwrap();
        std::os::unix::fs::symlink(other.path(), &place).unwrap();
        let error = data.ensure_aws().unwrap_err();
        assert!(
            matches!(&error, crate::error::Error::Unwritable { path, .. } if *path == place),
            "{error:?}"
        );
        assert_eq!(mode(), 0o755);
        fs::remove_file(&place).unwrap();
        fs::create_dir(&place).unwrap();
    }
}
