//! What a restore would not bring back as it was gives the plan a warning, and
//! an ordinary workspace gives none.

use super::*;
use crate::backend::FindsRewritten as _;

/// Returns a clone whose committed `.gitattributes` holds `rules`.
fn with_attributes(rules: &str) -> Setup {
    let setup = setup(Kind::Clone);
    setup.create();
    write(setup.checkout().join(".gitattributes"), rules);
    git(&setup.checkout(), &["add", ".gitattributes"]);
    git(
        &setup.checkout(),
        &["commit", "--quiet", "-m", "Attributes"],
    );
    setup
}

fn warnings(setup: &Setup) -> Vec<String> {
    setup.plan(ArchiveOptions::default()).warnings
}

/// Checks that the plan has one warning, which holds each of `parts`.
fn warns(setup: &Setup, parts: &[&str]) {
    let warnings = warnings(setup);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    for part in parts {
        assert!(warnings[0].contains(part), "{part}: {warnings:?}");
    }
}

fn set_mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt as _;
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

/// Archives and restores the workspace, and returns the bytes of `file`.
fn round_trip(setup: &Setup, file: &str) -> Vec<u8> {
    setup.archive_with(ArchiveOptions::default());
    setup.restore();
    fs::read(setup.checkout().join(file)).unwrap()
}

#[test]
fn an_uncommitted_file_whose_bytes_git_converts_is_named_and_does_change() {
    for (rules, file, bytes) in [
        ("*.bin text\n", "raw.bin", &b"\0a\r\nb\r\n"[..]),
        ("* text=auto\n", "notes.txt", b"one\r\ntwo\r\n"),
        ("*.id ident\n", "mine.id", b"$Id: mine$\n"),
        ("*.txt text eol=crlf\n", "notes.txt", b"one\ntwo\n"),
        (
            "*.u16 text working-tree-encoding=UTF-16\n",
            "note.u16",
            b"\xff\xfea\0\r\0\n\0",
        ),
    ] {
        let setup = with_attributes(rules);
        write(setup.checkout().join(file), bytes);
        assert_eq!(warnings(&setup).len(), 1, "{rules}");
        warns(&setup, &[&format!("\"{file}\""), "writes other bytes"]);
        assert_ne!(round_trip(&setup, file), bytes, "{rules}");
    }
}

#[test]
fn a_changed_tracked_file_whose_bytes_git_converts_is_named() {
    let setup = with_attributes("*.txt text\n");
    write(setup.checkout().join("notes.txt"), "one\n");
    git(&setup.checkout(), &["add", "notes.txt"]);
    git(&setup.checkout(), &["commit", "--quiet", "-m", "Notes"]);
    assert_eq!(warnings(&setup), [""; 0]);
    write(setup.checkout().join("notes.txt"), "one\r\ntwo\r\n");
    warns(&setup, &["\"notes.txt\"", "writes other bytes"]);
}

#[test]
fn a_file_that_the_conversions_leave_alone_is_not_named_and_comes_back() {
    for (rules, file, bytes) in [
        ("* text=auto\n", "notes.txt", &b"one\ntwo\n"[..]),
        ("* text=auto\n", "image.png", b"\0\r\n\r\n"),
        ("*.id ident\n", "plain.id", b"no keyword\n"),
        ("*.sh text eol=lf\n", "run.sh", b"#!/bin/sh\n"),
        ("*.txt text eol=crlf\n", "notes.txt", b"one\r\ntwo\r\n"),
        ("* text=auto\n", "new\nline.txt", b"one\n"),
    ] {
        let setup = with_attributes(rules);
        write(setup.checkout().join(file), bytes);
        assert_eq!(warnings(&setup), [""; 0], "{rules} {file:?}");
        assert_eq!(round_trip(&setup, file), bytes, "{rules} {file:?}");
    }
}

#[test]
fn a_line_ending_that_the_stored_version_has_too_is_not_named() {
    let setup = setup(Kind::Clone);
    setup.create();
    let checkout = setup.checkout();
    write(checkout.join("notes.txt"), "one\r\n");
    git(&checkout, &["add", "notes.txt"]);
    git(&checkout, &["commit", "--quiet", "-m", "Notes"]);
    write(checkout.join(".gitattributes"), "* text=auto\n");
    git(&checkout, &["add", ".gitattributes"]);
    git(&checkout, &["commit", "--quiet", "-m", "Attributes"]);
    write(checkout.join("notes.txt"), "one\r\ntwo\r\n");
    assert_eq!(warnings(&setup), [""; 0]);
    assert_eq!(round_trip(&setup, "notes.txt"), b"one\r\ntwo\r\n");
}

#[test]
fn a_file_with_a_defined_filter_is_named_also_when_it_is_clean_and_no_filter_runs() {
    let setup = with_attributes("*.nb filter=strip\n*.other filter=unknown\n");
    let checkout = setup.checkout();
    write(checkout.join("tracked.nb"), "clean\n");
    // A time before that of the index keeps git from reading the file again.
    let file = fs::File::options()
        .write(true)
        .open(checkout.join("tracked.nb"))
        .unwrap();
    let old = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
    file.set_modified(old).unwrap();
    git(&checkout, &["add", "tracked.nb"]);
    git(&checkout, &["commit", "--quiet", "-m", "Notebook"]);
    write(checkout.join("new.nb"), "untracked\n");
    write(checkout.join("plain.other"), "no such filter\n");
    let ran = setup.base.join("ran");
    let program = format!("touch '{}'; cat", ran.display());
    let config = setup.base.join("global");
    write(
        &config,
        format!("[filter \"strip\"]\n\tclean = \"{program}\"\n"),
    );
    let found = crate::git::with_env(&[("GIT_CONFIG_GLOBAL", config.to_str().unwrap())], || {
        Git.rewritten(&checkout, &[], &setup.base.join("scratch"))
            .unwrap()
    });
    assert_eq!(found.filtered, ["new.nb", "tracked.nb"]);
    assert_eq!(found.converted, [""; 0]);
    assert!(!ran.exists(), "the comparison ran the filter");
}

#[test]
fn a_defined_filter_gives_the_plan_a_warning() {
    let setup = with_attributes("*.nb filter=strip\n");
    let checkout = setup.checkout();
    write(checkout.join("tracked.nb"), "clean\n");
    git(&checkout, &["add", "tracked.nb"]);
    git(&checkout, &["commit", "--quiet", "-m", "Notebook"]);
    assert_eq!(warnings(&setup), [""; 0], "no filter is defined");
    git(&checkout, &["config", "filter.strip.clean", "cat"]);
    let warnings = warnings(&setup).join("\n");
    assert!(warnings.contains("\"tracked.nb\""), "{warnings}");
    assert!(warnings.contains("a filter of the git configuration"));
}

#[test]
fn the_comparison_changes_nothing_in_the_clone_and_leaves_no_file() {
    let setup = with_attributes("* text=auto\n");
    let checkout = setup.checkout();
    write(checkout.join("notes.txt"), "one\r\n");
    let objects = || git(&checkout, &["count-objects", "-v"]);
    let index = || fs::read(checkout.join(".git/index")).unwrap();
    git(&checkout, &["status"]);
    let before = (objects(), index());
    let planned = setup
        .workspaces
        .plan_archive(
            &setup.archives,
            &name(),
            ArchiveOptions::default(),
            Mode::DryRun,
        )
        .unwrap();
    assert!(matches!(planned, ArchivePlanned::Ready(_)));
    assert_eq!((objects(), index()), before);
    let data = setup.base.join("data/archives");
    let left = fs::read_dir(&data).map_or(0, Iterator::count);
    assert_eq!(left, 0, "{}", data.display());
}

#[test]
fn a_file_with_stricter_permissions_than_a_new_one_is_named_in_both_kinds() {
    use std::os::unix::fs::PermissionsExt as _;
    for kind in [Kind::Clone, Kind::Worktree] {
        let setup = setup(kind);
        setup.create();
        let secret = setup.checkout().join("secret.txt");
        write(&secret, "mine\n");
        assert_eq!(warnings(&setup), [""; 0]);
        set_mode(&secret, 0o600);
        warns(&setup, &["\"secret.txt\"", "permissions"]);
        // A wider mode, and the owner's execute bit, are no reason to ask.
        set_mode(&secret, 0o777);
        assert_eq!(warnings(&setup), [""; 0]);
        set_mode(&secret, 0o600);
        round_trip(&setup, "secret.txt");
        let mode = fs::metadata(&secret).unwrap().permissions().mode() & 0o777;
        assert_ne!(mode, 0o600);
    }
}

#[test]
fn a_key_or_a_rule_that_a_rebuilt_clone_lacks_is_named_without_its_value() {
    for (key, value) in [
        ("branch.side.description", "side notes"),
        ("branch.triage.description", "my notes"),
        ("branch.side.remote", "origin"),
        ("branch.side.merge", "refs/heads/other"),
        ("branch.triage.pushremote", "origin"),
        (
            "remote.origin.pushurl",
            "https://me:hunter2@example.com/a/b",
        ),
        ("remote.origin.tagopt", "--no-tags"),
        ("remote.pushdefault", "origin"),
    ] {
        let setup = setup(Kind::Clone);
        setup.create();
        git(&setup.checkout(), &["config", key, value]);
        warns(&setup, &["configuration keys", &format!("\"{key}\"")]);
        assert!(!warnings(&setup).join("\n").contains(value), "{key}");
        setup.archive_with(ArchiveOptions::default());
        setup.restore();
        let keys = git(&setup.checkout(), &["config", "--local", "--list"]);
        assert!(!keys.contains(&format!("{key}=")), "{keys}");
    }
}

#[test]
fn a_second_value_of_a_key_that_a_clone_writes_is_named() {
    for (key, value) in [
        ("remote.origin.fetch", "+refs/notes/*:refs/notes/*"),
        ("remote.origin.url", "https://example.com/second"),
    ] {
        let setup = setup(Kind::Clone);
        setup.create();
        git(&setup.checkout(), &["config", "--add", key, value]);
        warns(&setup, &[&format!("\"{key}\"")]);
    }
}

#[test]
fn the_rules_of_the_clones_own_attributes_file_are_named() {
    let setup = setup(Kind::Clone);
    setup.create();
    let info = setup.checkout().join(".git/info");
    fs::create_dir_all(&info).unwrap();
    write(info.join("attributes"), "# note\n*.md diff=markdown\n");
    warns(&setup, &["attribute rules", "*.md diff=markdown"]);
    assert!(!warnings(&setup).join("").contains("note"));
}

#[test]
fn an_ordinary_clone_with_an_upstream_and_the_marks_of_tools_has_no_warning() {
    let setup = setup(Kind::Clone);
    setup.create();
    let checkout = setup.checkout();
    write(checkout.join("change.txt"), "text\n");
    git(&checkout, &["add", "change.txt"]);
    git(&checkout, &["commit", "--quiet", "-m", "Change"]);
    git(&checkout, &["push", "--quiet", "-u", "origin", "HEAD"]);
    for (key, value) in [
        ("remote.origin.gh-resolved", "base"),
        ("branch.triage.gh-merge-base", "main"),
        ("branch.triage.vscode-merge-base", "origin/main"),
        ("branch.triage.github-pr-owner-number", "acme#app#12"),
    ] {
        git(&checkout, &["config", key, value]);
    }
    assert_eq!(warnings(&setup), [""; 0]);
    setup.archive_with(ArchiveOptions::default());
    setup.restore();
    let tracks = git(&checkout, &["config", "branch.triage.merge"]);
    assert_eq!(tracks.trim(), "refs/heads/triage");
}

#[test]
fn a_rebase_setting_is_named_unless_the_persons_configuration_writes_it() {
    let setup = setup(Kind::Clone);
    setup.create();
    git(
        &setup.checkout(),
        &["config", "branch.triage.rebase", "true"],
    );
    crate::git::with_env(&[("GIT_CONFIG_GLOBAL", "/dev/null")], || {
        warns(&setup, &["\"branch.triage.rebase\""]);
    });
    let config = setup.base.join("global");
    write(&config, "[branch]\n\tautoSetupRebase = always\n");
    let warnings = crate::git::with_env(&[("GIT_CONFIG_GLOBAL", config.to_str().unwrap())], || {
        warnings(&setup)
    });
    assert_eq!(warnings, [""; 0]);
}
