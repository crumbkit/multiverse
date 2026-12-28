//! The states of an unchanged checkout, of its git directory and of its
//! configuration that a restore does not bring back as they were.

use super::*;

/// Commits `text` as `file` in the checkout of `setup`.
fn commit(setup: &Setup, file: &str, text: &[u8]) {
    let checkout = setup.checkout();
    write(checkout.join(file), text);
    git(&checkout, &["add", file]);
    git(&checkout, &["commit", "--quiet", "-m", file]);
}

/// Returns a new workspace of `kind`.
fn made(kind: Kind) -> Setup {
    let setup = alone(kind);
    setup.create();
    setup
}

#[test]
fn an_unchanged_file_whose_bytes_git_would_write_otherwise_is_named_and_does_change() {
    for (rules, file, stored, held) in [
        (
            "* text=auto\n",
            "notes.txt",
            &b"one\ntwo\n"[..],
            &b"one\r\ntwo\r\n"[..],
        ),
        ("*.txt text eol=crlf\n", "notes.txt", b"one\n", b"one\n"),
        ("*.id ident\n", "mine.id", b"$Id$\n", b"$Id: mine$\n"),
        ("*.bin text\n", "raw.bin", b"\0a\n", b"\0a\r\n"),
    ] {
        let setup = with_attributes(rules);
        let checkout = setup.checkout();
        commit(&setup, file, stored);
        write(checkout.join(file), held);
        git(&checkout, &["add", "--renormalize", "."]);
        assert_eq!(git(&checkout, &["status", "--porcelain"]), "", "{rules}");
        warns(&setup, &[&format!("\"{file}\""), "writes other bytes"]);
        assert_ne!(round_trip(&setup, file), held, "{rules}");
    }
}

#[test]
fn unchanged_files_that_come_back_the_same_need_no_comparison() {
    let setup = with_attributes("* text=auto\n");
    let checkout = setup.checkout();
    commit(&setup, "lf.txt", b"one\n");
    commit(&setup, "image.png", b"\0\r\n");
    commit(&setup, "empty", b"");
    let scratch = setup.base.join("scratch");
    let found = Git.rewritten(&checkout, &[], &scratch).unwrap();
    assert_eq!(found.converted, [""; 0]);
    assert!(!scratch.exists(), "a file was written for the comparison");
}

#[test]
fn an_unchanged_crlf_file_that_git_writes_with_crlf_is_not_named() {
    let setup = with_attributes("*.txt text eol=crlf\n");
    commit(&setup, "notes.txt", b"one\r\n");
    assert_eq!(warnings(&setup), [""; 0]);
    assert_eq!(round_trip(&setup, "notes.txt"), b"one\r\n");
}

#[test]
fn a_setting_or_an_attribute_counts_as_git_reads_it() {
    for (rules, setting) in [
        // A key without a value is true.
        ("*.md diff\n", "\tautocrlf\n"),
        // git ignores an `eol` that is neither `lf` nor `crlf`.
        ("*.txt -eol\n", "\tautocrlf = true\n"),
        ("*.txt eol=foo\n", "\tautocrlf = true\n"),
    ] {
        let setup = with_attributes(rules);
        let checkout = setup.checkout();
        commit(&setup, "notes.txt", b"one\n");
        let config = checkout.join(".git/config");
        let text = fs::read_to_string(&config).unwrap();
        write(&config, format!("{text}[core]\n{setting}"));
        let scratch = setup.base.join("scratch");
        let found = Git.rewritten(&checkout, &[], &scratch).unwrap();
        assert!(
            found.converted.contains(&"notes.txt".to_owned()),
            "{rules}{setting}{found:?}"
        );
    }
}

#[test]
fn an_ignored_attributes_file_above_an_uncommitted_file_is_named() {
    let setup = made(Kind::Clone);
    let checkout = setup.checkout();
    commit(&setup, ".gitignore", b"/sub/.gitattributes\n/built/\n");
    for dir in ["sub", "built"] {
        fs::create_dir_all(checkout.join(dir)).unwrap();
        write(checkout.join(dir).join(".gitattributes"), "*.md diff\n");
    }
    write(checkout.join("other.txt"), "elsewhere\n");
    assert_eq!(warnings(&setup), [""; 0], "its rules reach no such file");
    write(checkout.join("sub/notes.txt"), "mine\n");
    warns(&setup, &["\"sub/.gitattributes\"", "git ignores"]);
}

#[test]
fn contents_of_git_lfs_in_the_clone_give_a_warning() {
    let setup = made(Kind::Clone);
    let objects = setup.checkout().join(".git/lfs/objects/ab/cd");
    fs::create_dir_all(&objects).unwrap();
    assert_eq!(warnings(&setup), [""; 0], "no file lies there");
    write(objects.join("abcd"), "contents");
    warns(&setup, &["Git LFS", "never pushed"]);
}

#[test]
fn an_upstream_whose_address_holds_a_credential_is_named_without_it_and_not_recorded() {
    for (address, hidden) in [
        ("https://me:hunter2@example.com/a/b", true),
        ("https://hunter2@example.com/a/b", true),
        ("ssh://git:hunter2@example.com/a/b", true),
        ("ssh://git@example.com/a/b", false),
        ("git@example.com:a/b", false),
        ("https://example.com/a@b", false),
    ] {
        let setup = made(Kind::Clone);
        let checkout = setup.checkout();
        for (key, value) in [("remote", address), ("merge", "refs/heads/triage")] {
            git(
                &checkout,
                &["config", &format!("branch.triage.{key}"), value],
            );
        }
        if hidden {
            warns(&setup, &["will have no upstream"]);
            assert!(!warnings(&setup).join("").contains("hunter2"));
        } else {
            assert_eq!(warnings(&setup), [""; 0], "{address}");
        }
        let archive = setup.archive_with(ArchiveOptions::default());
        let record = serde_json::to_string(&archive).unwrap();
        assert!(!record.contains("hunter2"), "{address}");
        assert_eq!(archive.checkouts[0].upstream.is_none(), hidden, "{address}");
        setup.restore();
        let keys = git(&checkout, &["config", "--local", "--list"]);
        assert_eq!(keys.contains("branch.triage.merge"), !hidden, "{keys}");
    }
}

#[test]
fn the_configuration_of_a_worktree_alone_is_named_without_its_value() {
    let setup = made(Kind::Worktree);
    let checkout = setup.checkout();
    assert_eq!(warnings(&setup), [""; 0]);
    git(&checkout, &["config", "extensions.worktreeConfig", "true"]);
    assert_eq!(warnings(&setup), [""; 0], "it has none of its own");
    let own = ["config", "--worktree", "user.email", "me@example.com"];
    git(&checkout, &own);
    warns(&setup, &["the restored worktree", "\"user.email\""]);
    assert!(!warnings(&setup).join("").contains("me@example.com"));
}

#[test]
fn a_branch_that_tracks_its_own_name_on_origin_gives_no_warning_and_another_upstream_does() {
    let setup = made(Kind::Clone);
    let checkout = setup.checkout();
    git(&checkout, &["push", "--quiet", "-u", "origin", "HEAD"]);
    git(&checkout, &["switch", "--quiet", "-c", "second"]);
    git(&checkout, &["push", "--quiet", "-u", "origin", "HEAD"]);
    assert_eq!(warnings(&setup), [""; 0]);
    git(&checkout, &["switch", "--quiet", "main"]);
    assert_eq!(warnings(&setup), [""; 0]);
    git(
        &checkout,
        &["config", "branch.second.merge", "refs/heads/other"],
    );
    warns(
        &setup,
        &["\"branch.second.merge\"", "\"branch.second.remote\""],
    );
}

#[test]
fn a_value_that_a_new_clone_does_not_write_is_named() {
    for (key, value) in [
        ("core.logallrefupdates", "always"),
        ("core.filemode", "false"),
        ("maintenance.auto", "true"),
    ] {
        let setup = made(Kind::Clone);
        git(&setup.checkout(), &["config", key, value]);
        warns(&setup, &[&format!("\"{key}\"")]);
    }
}

#[test]
fn a_rebase_setting_of_an_included_or_a_system_file_counts() {
    let setup = made(Kind::Clone);
    git(
        &setup.checkout(),
        &["config", "branch.triage.rebase", "true"],
    );
    warns(&setup, &["\"branch.triage.rebase\""]);
    let (outer, inner) = (setup.base.join("outer"), setup.base.join("inner"));
    write(&inner, "[branch]\n\tautoSetupRebase = always\n");
    write(&outer, format!("[include]\n\tpath = {}\n", inner.display()));
    let outer = outer.to_str().unwrap();
    for (global, system) in [(outer, "/dev/null"), ("/dev/null", outer)] {
        let variables = [
            ("GIT_CONFIG_GLOBAL", global),
            ("GIT_CONFIG_SYSTEM", system),
            ("GIT_CONFIG_NOSYSTEM", "0"),
        ];
        let warnings = crate::git::with_env(&variables, || warnings(&setup));
        assert_eq!(warnings, [""; 0], "{variables:?}");
    }
}

#[test]
fn the_comparison_runs_no_hook_of_the_clone() {
    let setup = with_attributes("* text=auto\n");
    let checkout = setup.checkout();
    write(checkout.join("notes.txt"), "one\r\n");
    let hook = checkout.join(".git/hooks/post-index-change");
    let ran = setup.base.join("ran");
    fs::create_dir_all(hook.parent().unwrap()).unwrap();
    write(&hook, format!("#!/bin/sh\ntouch '{}'\n", ran.display()));
    set_mode(&hook, 0o755);
    let scratch = setup.base.join("scratch");
    let found = Git.rewritten(&checkout, &[], &scratch).unwrap();
    assert_eq!(found.converted, ["notes.txt"]);
    assert!(!ran.exists());
}
