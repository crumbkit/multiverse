#![expect(
    clippy::disallowed_methods,
    reason = "the tests write fake binaries and check that none of them ran"
)]

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use super::super::facts::FLOCI;
use super::super::{BinaryRefusalCode, HostServer, find};
use super::{FLOCI_PINS, Pin, check, digests_of};
use crate::store::file_digest;

/// The lines of `sha256sums.txt` of Floci's release 2.7.0, tag commit
/// a1562d0e, for the four builds that mxv runs.
const RELEASE_SUMS: &str = "\
f12bf83f678b5d7fedfdc29697aff828e85a7c9b968c4ccfed7bca44300fe778  floci-aws-darwin-amd64
92942cac5540860f73e75cf34fb519bb0a86303425ddd991544e9d24c2d3e418  floci-aws-darwin-arm64
ce417f693d03c28efb4f12048c3e60d48c14816d413e36a245c6e44624d8ecc1  floci-aws-linux-amd64
379c7f9f40c31bb267af87478d85caff659ae1fa77fd1523e83763bbbe5a97fa  floci-aws-linux-arm64
";

/// Writes an executable `floci-aws` in `dir` that writes the file `ran` beside
/// it when it runs, so a test can tell that mxv never started it.
fn floci(dir: &Path) -> PathBuf {
    fs::create_dir_all(dir).unwrap();
    let path = dir.join("floci-aws");
    fs::write(&path, "#!/bin/sh\ntouch \"$(dirname \"$0\")/ran\"\n").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    path
}

#[test]
fn mxv_pins_the_four_floci_2_7_0_builds_that_the_release_sums_list() {
    let pinned: Vec<String> = FLOCI_PINS
        .iter()
        .map(|pin| format!("{}  floci-aws-{}", pin.sha256, pin.platform))
        .collect();
    let released: Vec<&str> = RELEASE_SUMS.lines().collect();
    assert_eq!(pinned, released);
    assert_eq!(FLOCI.floor, "2.7.0");
}

#[test]
fn a_floci_whose_sha256_is_pinned_is_admitted_as_the_pinned_version_without_being_run() {
    let dir = tempfile::tempdir().unwrap();
    let path = floci(dir.path());
    let digest = file_digest(&path).unwrap();
    let pins = [Pin {
        platform: "test",
        sha256: Box::leak(digest.into_boxed_str()),
    }];
    let version = check(&path, &pins, &FLOCI).unwrap();
    assert_eq!(version.to_string(), "2.7.0");
    assert!(!dir.path().join("ran").exists(), "mxv ran floci-aws");
}

#[test]
fn a_floci_whose_sha256_is_not_pinned_is_refused_naming_2_7_0_and_its_download() {
    let dir = tempfile::tempdir().unwrap();
    let path = floci(&dir.path().join("bin"));
    let digest = file_digest(&path).unwrap();
    let work = tempfile::tempdir().unwrap();
    let Err(refusal) = find(HostServer::Floci, &[dir.path().join("bin")], work.path()) else {
        panic!("a floci-aws of another build was admitted");
    };
    assert_eq!(refusal.code, BinaryRefusalCode::TooOld);
    assert_eq!(refusal.program, "floci-aws");
    for part in [
        path.display().to_string().as_str(),
        digest.as_str(),
        "Floci 2.7.0",
        "https://github.com/floci-io/floci/releases/tag/2.7.0",
        "sha256sums.txt",
    ] {
        assert!(refusal.message.contains(part), "{}", refusal.message);
    }
    assert!(!dir.path().join("bin/ran").exists(), "mxv ran floci-aws");
}

#[test]
fn a_floci_replaced_between_two_lookups_in_one_process_is_checked_again_and_refused() {
    let dir = tempfile::tempdir().unwrap();
    let path = floci(dir.path());
    let digest = file_digest(&path).unwrap();
    let pins = [Pin {
        platform: "test",
        sha256: Box::leak(digest.into_boxed_str()),
    }];
    check(&path, &pins, &FLOCI).unwrap();
    check(&path, &pins, &FLOCI).unwrap();
    assert_eq!(
        digests_of(&path),
        1,
        "mxv read an unchanged floci-aws again"
    );
    let other = dir.path().join("download");
    fs::write(&other, "#!/bin/sh\nexit 1\n").unwrap();
    fs::set_permissions(&other, fs::Permissions::from_mode(0o755)).unwrap();
    fs::rename(&other, &path).unwrap();
    let Err(refusal) = check(&path, &pins, &FLOCI) else {
        panic!("a replaced floci-aws was admitted by the digest of the file it replaced");
    };
    assert_eq!(refusal.code, BinaryRefusalCode::TooOld);
    assert_eq!(
        digests_of(&path),
        2,
        "mxv did not read the replaced floci-aws"
    );
}

#[test]
fn no_floci_on_path_is_refused_as_missing() {
    let dir = tempfile::tempdir().unwrap();
    let Err(refusal) = find(HostServer::Floci, &[dir.path().to_path_buf()], dir.path()) else {
        panic!("a floci-aws was found in an empty directory");
    };
    assert_eq!(refusal.code, BinaryRefusalCode::Missing);
    assert_eq!(refusal.program, "floci-aws");
}
