//! Tests of the rule that says which access of a unit is routine, with real
//! checkouts and git.

use std::fs;
use std::path::Path;

use phase::{Grant, GrantPlace, Permissions};

use super::{BUILD_FOLDERS, Judge, Judged, Routine, WriteReason, is_git};
use crate::testing::{Fixture, fixture, git, own_path, write};

/// Returns the permissions that write `paths`.
fn writes(paths: &[&str]) -> Permissions {
    let mut permissions = Permissions::default();
    permissions
        .write
        .extend(paths.iter().map(|&path| path.to_owned()));
    permissions
}

/// Returns what the rule makes of `permissions` in `checkout`.
fn judged(checkout: &Path, permissions: &Permissions) -> Judged {
    let request = Grant::of(Some(permissions));
    Judge::new(own_path()).judge(request, Some(checkout))
}

/// Returns why the write path `path` asks in `checkout`, or `None` when it does
/// not.
fn reason(checkout: &Path, path: &str) -> Option<WriteReason> {
    let judged = judged(checkout, &writes(&[path]));
    let reason = judged.reasons.get(path).copied();
    assert_eq!(judged.asks.is_some(), reason.is_some(), "{path}");
    assert_eq!(judged.routine.is_some(), reason.is_none(), "{path}");
    reason
}

/// Returns a checkout whose `.gitignore` ignores every build folder and `.env`.
fn checkout() -> Fixture {
    let fixture = fixture();
    write(
        fixture.clone.join(".gitignore"),
        "target/\nnode_modules/\ndist/\nbuild/\n.cache/\n.env\n",
    );
    fixture
}

/// Commits the file `path` of `checkout`, also when git ignores it.
fn track(checkout: &Path, path: &str) {
    fs::create_dir_all(checkout.join(path).parent().unwrap()).unwrap();
    write(checkout.join(path), "tracked\n");
    git(checkout, &["add", "--force", path]);
    git(checkout, &["commit", "--quiet", "-m", "Track a file"]);
}

#[test]
fn a_write_to_a_build_folder_that_git_ignores_is_routine() {
    let fixture = checkout();
    for path in [
        "target",
        "target/",
        "./target",
        "target/debug/build",
        "web/node_modules/.vite",
        "node_modules",
        "dist",
        "build",
        "web/.cache",
    ] {
        assert_eq!(reason(&fixture.clone, path), None, "{path}");
    }
    // The answer is the same once the folders exist.
    fs::create_dir_all(fixture.clone.join("web/node_modules/.vite")).unwrap();
    assert_eq!(reason(&fixture.clone, "web/node_modules/.vite"), None);
}

#[test]
fn a_write_outside_the_build_folders_asks_also_when_git_ignores_it() {
    let fixture = checkout();
    let checkout = &fixture.clone;
    write(
        checkout.join(".gitignore"),
        "target/\n.env\n.envrc\n.cargo/\n.claude/\n.husky/\nTarget/\n",
    );
    write(checkout.join(".env"), "KEY=made-up\n");
    for path in [
        ".cargo",
        ".claude",
        ".husky",
        "mxv.toml",
        "mise.toml",
        ".envrc",
        ".env",
        "src",
        "Target",
        "targets",
        "web",
        ".",
        "../target",
        "/target",
    ] {
        assert_eq!(
            reason(checkout, path),
            Some(WriteReason::NotBuildFolder),
            "{path}"
        );
    }
}

#[test]
fn a_write_with_a_git_part_asks_also_inside_a_build_folder() {
    let fixture = checkout();
    for path in [
        "vendor/x/.git/hooks",
        "vendor/x/.git/build",
        "target/.git",
        "target/x/.GIT/hooks",
        "target/.g\u{200c}it/hooks",
    ] {
        assert_eq!(
            reason(&fixture.clone, path),
            Some(WriteReason::GitFolder),
            "{path:?}"
        );
    }
    assert!(!is_git(".github") && !is_git("git") && !is_git(".gitignore"));
}

#[test]
fn a_build_folder_that_git_does_not_ignore_asks() {
    let fixture = fixture();
    let checkout = &fixture.clone;
    assert_eq!(reason(checkout, "target"), Some(WriteReason::NotIgnored));

    // A folder below an ignored one does not make the write above it routine.
    write(checkout.join(".gitignore"), "build/out/\n");
    assert_eq!(reason(checkout, "build"), Some(WriteReason::NotIgnored));
    assert_eq!(reason(checkout, "build/out"), Some(WriteReason::NotIgnored));
}

#[test]
fn a_build_folder_with_a_tracked_file_asks_and_so_does_a_path_inside_it() {
    let fixture = checkout();
    track(&fixture.clone, "build/release.sh");

    for (path, expected) in [
        ("build", WriteReason::HoldsTracked),
        // The tracked file lies beside the first path and at the second.
        ("build/out", WriteReason::NotIgnored),
        ("build/release.sh", WriteReason::NotIgnored),
    ] {
        assert_eq!(reason(&fixture.clone, path), Some(expected), "{path}");
    }
    // Another build folder inside it holds nothing tracked.
    assert_eq!(reason(&fixture.clone, "build/x/target"), None);
}

#[test]
fn a_folder_with_a_tracked_file_that_no_rule_ignores_names_the_file() {
    let fixture = fixture();
    let checkout = &fixture.clone;
    track(checkout, "dist/app.js");
    assert_eq!(reason(checkout, "dist"), Some(WriteReason::HoldsTracked));
    assert_eq!(
        WriteReason::HoldsTracked.words(),
        "which holds a file that git tracks"
    );
}

#[test]
fn a_tracked_folder_under_another_letter_case_asks() {
    let fixture = checkout();
    let checkout = &fixture.clone;
    track(checkout, "Build/release.sh");
    // Only a file system that ignores case finds `Build` under `build`. On
    // another one the index alone gives the reason.
    let (folder, inside) = if checkout.join("build").exists() {
        (WriteReason::Unchecked, WriteReason::Unchecked)
    } else {
        (WriteReason::HoldsTracked, WriteReason::NotIgnored)
    };
    assert_eq!(reason(checkout, "build"), Some(folder));
    assert_eq!(reason(checkout, "build/out"), Some(inside));
}

/// Puts the file `path` in the index of `checkout` and not on the disk, as in a
/// sparse checkout.
fn track_in_the_index(checkout: &Path, path: &str) {
    write(checkout.join("file"), "tracked\n");
    let object = git(checkout, &["hash-object", "-w", "file"]);
    let entry = format!("100755,{},{path}", object.trim());
    git(checkout, &["update-index", "--add", "--cacheinfo", &entry]);
}

#[test]
fn a_build_folder_older_than_the_tracked_folder_of_another_case_asks() {
    let fixture = checkout();
    let checkout = &fixture.clone;
    fs::create_dir(checkout.join("build")).unwrap();
    assert_eq!(reason(checkout, "build"), None);

    track_in_the_index(checkout, "Build/run.sh");

    assert_eq!(reason(checkout, "build"), Some(WriteReason::HoldsTracked));
    assert_eq!(reason(checkout, "build/out"), Some(WriteReason::NotIgnored));
}

#[test]
fn a_tracked_folder_of_another_case_that_the_disk_lacks_makes_the_write_ask() {
    let fixture = checkout();
    let checkout = &fixture.clone;
    track_in_the_index(checkout, "Build/run.sh");
    assert!(!checkout.join("Build").exists());

    assert_eq!(reason(checkout, "build"), Some(WriteReason::HoldsTracked));
    // Another build folder below it holds nothing tracked.
    assert_eq!(reason(checkout, "build/x/target"), None);
}

#[test]
fn a_tracked_file_below_a_parent_of_another_case_makes_the_write_ask() {
    let fixture = checkout();
    let checkout = &fixture.clone;
    fs::create_dir_all(checkout.join("web/build")).unwrap();
    assert_eq!(reason(checkout, "web/build"), None);

    track_in_the_index(checkout, "Web/build/run.sh");

    assert_eq!(
        reason(checkout, "web/build"),
        Some(WriteReason::HoldsTracked)
    );
    assert_eq!(reason(checkout, "web/dist"), None);
}

#[test]
fn a_build_folder_that_is_a_link_or_lies_behind_one_asks() {
    let fixture = checkout();
    let checkout = &fixture.clone;
    fs::create_dir(checkout.join(".claude")).unwrap();
    fs::create_dir_all(checkout.join("web/node_modules")).unwrap();
    let link = std::os::unix::fs::symlink::<&str, std::path::PathBuf>;
    link(".claude", checkout.join("target")).unwrap();
    link("../../.claude", checkout.join("web/node_modules/.vite")).unwrap();
    link("web", checkout.join("app")).unwrap();
    link("nowhere", checkout.join("dist")).unwrap();

    for path in [
        "target",
        "target/debug",
        "web/node_modules/.vite",
        "app/node_modules",
        "dist",
    ] {
        assert_eq!(
            reason(checkout, path),
            Some(WriteReason::Unchecked),
            "{path}"
        );
    }
    assert_eq!(reason(checkout, "web/node_modules"), None);
}

#[test]
fn a_file_in_place_of_a_build_folder_asks_and_a_file_inside_one_does_not() {
    let fixture = checkout();
    let checkout = &fixture.clone;
    write(checkout.join("dist"), "a file\n");
    fs::create_dir(checkout.join("target")).unwrap();
    write(checkout.join("target/log"), "a file\n");

    assert_eq!(reason(checkout, "dist"), Some(WriteReason::Unchecked));
    assert_eq!(reason(checkout, "target/log"), None);
}

#[test]
fn a_build_folder_of_a_submodule_or_of_a_repository_inside_the_checkout_asks() {
    let fixture = checkout();
    let checkout = &fixture.clone;
    let origin = fixture.origin.display().to_string();
    git(
        checkout,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "--quiet",
            "add",
            &origin,
            "vendor/lib",
        ],
    );
    let other = checkout.join("vendor/other");
    fs::create_dir_all(&other).unwrap();
    git(&other, &["init", "--quiet"]);
    let own = checkout.join("target");
    fs::create_dir(&own).unwrap();
    git(&own, &["init", "--quiet"]);

    for path in ["vendor/lib/target", "vendor/other/target", "target"] {
        assert_eq!(
            reason(checkout, path),
            Some(WriteReason::Unchecked),
            "{path}"
        );
    }
}

#[test]
fn a_checkout_where_git_fails_asks() {
    let fixture = checkout();
    let checkout = &fixture.clone;
    write(checkout.join(".git/config"), "[core\n");
    assert_eq!(reason(checkout, "target"), Some(WriteReason::Unchecked));

    fs::remove_dir_all(checkout.join(".git")).unwrap();
    assert_eq!(reason(checkout, "target"), Some(WriteReason::Unchecked));

    let gone = checkout.join("gone");
    assert_eq!(reason(&gone, "target"), Some(WriteReason::Unchecked));
    let unknown = Judge::new(own_path()).judge(Grant::of(Some(&writes(&["target"]))), None);
    assert_eq!(unknown.reasons["target"], WriteReason::Unchecked);
}

#[test]
fn the_ports_and_the_targets_are_routine_and_a_secret_is_not() {
    let fixture = checkout();
    let mut permissions = writes(&["target", "data"]);
    permissions.listen.insert("api".parse().unwrap());
    permissions.connect.insert("db".to_owned());
    permissions.secrets.insert("KEY".to_owned());

    let judged = judged(&fixture.clone, &permissions);

    let mut asks = writes(&["data"]);
    asks.secrets.insert("KEY".to_owned());
    assert_eq!(judged.asks, Some(Grant::Sandboxed(asks)));
    let mut routine = writes(&["target"]);
    routine.listen = permissions.listen;
    routine.connect = permissions.connect;
    assert_eq!(judged.routine, Some(routine));
}

#[test]
fn a_unit_outside_the_sandbox_asks_and_one_without_permissions_is_routine() {
    let fixture = checkout();
    let mut judge = Judge::new(own_path());

    let outside = judge.judge(Grant::of(None), Some(&fixture.clone));
    assert_eq!(outside.asks, Some(Grant::Unsandboxed));
    assert_eq!(outside.routine, None);

    let bare = judged(&fixture.clone, &Permissions::default());
    assert_eq!(bare.asks, None);
    let mut routine = Routine::default();
    routine.add("api", None, bare.routine.unwrap());
    assert_eq!(routine.count(), 1);
    let (_, words) = routine.units().next().unwrap();
    assert_eq!(
        words,
        ["run in the sandbox, writing only its own state and temporary directories"]
    );
}

#[test]
fn units_of_one_name_from_two_files_keep_their_routine_access_apart() {
    let mut routine = Routine::default();
    routine.add("api", Some(GrantPlace::Workspace), writes(&["target"]));
    let mut other = Routine::default();
    let checkout = Some(GrantPlace::Checkout("/nowhere/shop".into()));
    other.add("api", checkout.clone(), writes(&["target"]));
    other.add("api", checkout, writes(&["dist"]));

    routine.merge(other);

    assert_eq!(routine.count(), 3);
    assert_eq!(routine.units().count(), 2);
}

#[test]
fn the_build_folders_are_the_five_that_a_person_approved() {
    assert_eq!(
        BUILD_FOLDERS,
        ["target", "node_modules", "dist", "build", ".cache"]
    );
}
