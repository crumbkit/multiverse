//! `mxv definition`, `mxv new` and `mxv add` while the folder that they read changes.

use std::fs;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};

use crate::inside::{LIB, LIB_URL, lib, origin, with_filter, with_origin, workspace};
use crate::support::{PATH, git};
use crate::{Setup, write_text};

/// Runs `command` of mxv again and again, each time with a git that runs the shell
/// line `change` before another one of its commands, until it makes no change any
/// more. The shell line `after` runs before the command that follows. Checks after
/// each run that no filter ran, and undoes the change with `restore`. Returns what
/// each run printed, the one without a change last.
fn changed_before_each(
    setup: &Setup,
    command: &[&str],
    (change, after): (&str, &str),
    restore: &dyn Fn(),
) -> Vec<String> {
    let root = setup.root();
    let (programs, count) = (root.join("programs"), root.join("count"));
    let script = format!(
        "#!/bin/sh\nPATH='{PATH}'\necho x >> '{count}'\nif [ $(grep -c x '{count}') -ge \"$AT\" ] && mkdir '{count}.began' 2>/dev/null; then {change}; mkdir '{count}.done'; elif [ -d '{count}.done' ] && mkdir '{count}.after' 2>/dev/null; then {after}; fi\nexec git \"$@\"\n",
        count = count.display()
    );
    write_text(&programs.join("git"), &script);
    let mode = fs::Permissions::from_mode(0o755);
    fs::set_permissions(programs.join("git"), mode).unwrap();
    let began = root.join("count.began");
    let mut printed = Vec::new();
    loop {
        write_text(&count, "");
        let at = printed.len() + 1;
        let run = setup
            .command(command)
            .arg("--json")
            .env("AT", at.to_string());
        let run = run.env("PATH", format!("{}:{PATH}", programs.display()));
        let output = run.output().unwrap();
        let text = String::from_utf8(output.stdout).unwrap();
        assert!(
            !root.join("ran").exists(),
            "{command:?} read the other repository after a change before its git command {at}: {text}"
        );
        if !began.exists() {
            printed.push(text);
            return printed;
        }
        fs::remove_dir(&began).unwrap();
        // A change that ends the git command leaves no `count.done`.
        for left in ["count.done", "count.after"] {
            let _ = fs::remove_dir(root.join(left));
        }
        restore();
        printed.push(text);
    }
}

/// Makes a workspace with the linked worktree `.claude/worktrees/x`, and a repository
/// elsewhere with a filter. Returns the worktree's folder, the text of its `.git`
/// file, and the text that leads to the other repository.
fn worktree_and_other(setup: &Setup) -> (PathBuf, String, String) {
    let checkout = workspace(setup);
    git(&checkout, &["remote", "set-url", "origin", LIB_URL]);
    let kept = checkout.join(".claude/worktrees/x");
    let add = ["worktree", "add", "--quiet", "--detach"];
    git(&checkout, &[&add[..], &[kept.to_str().unwrap()]].concat());
    let manifest = format!("clone_on_new = [\"cache/\"]\n{LIB}");
    let other = setup.repository("other", &[("mxv.toml", &manifest)], LIB_URL);
    with_filter(setup, &other);
    let common = ["rev-parse", "--path-format=absolute", "--git-dir"];
    let own = format!("gitdir: {}", git(&kept, &common));
    let leads = format!("gitdir: {}\n", other.join(".git").display());
    write_text(&kept.join("mxv.toml"), &manifest);
    write_text(&kept.join(".gitignore"), "cache/\n");
    write_text(&kept.join("cache/kept.txt"), "kept\n");
    (kept, own, leads)
}

/// Gives `from` the name `to`.
#[expect(
    clippy::disallowed_methods,
    reason = "the test moves a folder as another program does"
)]
fn rename(from: &Path, to: &Path) {
    fs::rename(from, to).unwrap();
}

/// Checks that the filter of [`with_filter`] runs once git reads `folder`.
fn filter_runs(setup: &Setup, folder: &Path) {
    git(folder, &["--no-optional-locks", "status"]);
    assert!(setup.root().join("ran").exists(), "the filter does not run");
}

#[test]
fn a_definition_does_not_read_a_repository_that_appears_after_the_check() {
    let setup = Setup::new();
    let checkout = workspace(&setup);
    let url = "https://github.com/acme/app.git";
    git(&checkout, &["remote", "set-url", "origin", url]);
    let lib = lib(&setup, "workspaces/fix/app/target/lib");
    with_filter(&setup, &lib);
    let (own, aside) = (lib.join(".git"), setup.root().join("aside"));
    let back = || rename(&own, &aside);
    rename(&own, &aside);
    let named = lib.display().to_string();
    let change = format!("mv '{}' '{}'", aside.display(), own.display());
    let command = ["definition", "--repo", &named];
    let printed = changed_before_each(&setup, &command, (&change, ":"), &back);
    let has = |code: &str| printed.iter().any(|text| text.contains(code));
    assert!(has("mxv::repository::inside_checkout"), "{printed:?}");
    assert!(!has("\"service\":\"github.com/acme/lib\""), "{printed:?}");
    rename(&aside, &own);
    filter_runs(&setup, &lib);
}

#[test]
fn a_definition_reads_a_worktree_through_the_git_directory_that_the_check_found() {
    let setup = Setup::new();
    let (kept, own, leads) = worktree_and_other(&setup);
    let (file, other) = (kept.join(".git"), setup.root().join("leads"));
    write_text(&other, &leads);
    let named = kept.display().to_string();
    let change = format!("cp '{}' '{}'", other.display(), file.display());
    let command = ["definition", "--repo", &named];
    let back = || write_text(&file, &own);
    changed_before_each(&setup, &command, (&change, ":"), &back);
    // Without its file, git finds the checkout around the folder.
    let change = format!("rm '{}'", file.display());
    changed_before_each(&setup, &command, (&change, ":"), &back);
    let (folder, aside) = (kept.display(), setup.root().join("aside"));
    let change = format!("mv '{folder}' '{}'; mkdir '{folder}'", aside.display());
    let back = || {
        if aside.exists() {
            fs::remove_dir(&kept).unwrap();
            rename(&aside, &kept);
        }
    };
    let printed = changed_before_each(&setup, &command, (&change, ":"), &back);
    let replaced = "mxv::repository::replaced";
    let has = printed.iter().any(|text| text.contains(replaced));
    assert!(has, "{printed:?}");
    write_text(&file, &leads);
    filter_runs(&setup, &kept);
}

#[test]
fn a_new_checkout_takes_ignored_folders_through_the_git_directory_that_the_checkout_keeps() {
    let setup = Setup::new();
    let (kept, own, leads) = worktree_and_other(&setup);
    let url = setup.root().join("origin.git").display().to_string();
    git(&kept, &["remote", "set-url", "origin", &url]);
    let person = setup.root().join("app");
    let listing = "version = 1\n\n[workspace]\nrepos = [\"github.com/acme/person\"]\n";
    write_text(&person.join("mxv.toml"), listing);
    git(&person, &["add", "mxv.toml"]);
    git(&person, &["commit", "--quiet", "-m", "List"]);
    git(&person, &["push", "--quiet", "origin", "HEAD:main"]);
    let second = setup.root().join("other");
    with_origin(&setup, &second);
    git(&second, &["remote", "set-url", "origin", &origin(&setup)]);
    let (exit, document, stderr) = setup.json(&["new", "second", "--repo", "app"]);
    assert_eq!(exit, 0, "{document}{stderr}");
    let (file, other) = (kept.join(".git"), setup.root().join("leads"));
    write_text(&other, &leads);
    let named = kept.display().to_string();
    let change = format!("cp '{}' '{}'", other.display(), file.display());
    let commands: [&[&str]; 3] = [
        &["new", "next", "--from", &named, "--dry-run"],
        &["new", "next", "--repo", &named, "--dry-run"],
        &[
            "add",
            "--workspace",
            "second",
            "--repo",
            &named,
            "--as",
            "next",
            "--dry-run",
        ],
    ];
    for command in commands {
        let printed =
            changed_before_each(&setup, command, (&change, ":"), &|| write_text(&file, &own));
        let last = printed.last().unwrap();
        assert!(last.contains(": cache/"), "{last}");
    }
    write_text(&file, &leads);
    filter_runs(&setup, &kept);
}

#[test]
fn a_new_checkout_is_not_made_of_a_repository_that_appears_after_the_check() {
    let setup = Setup::new();
    let (kept, own, leads) = worktree_and_other(&setup);
    let second = setup.root().join("other");
    with_origin(&setup, &second);
    git(&second, &["remote", "set-url", "origin", &origin(&setup)]);
    let (exit, document, stderr) = setup.json(&["new", "second", "--repo", "app"]);
    assert_eq!(exit, 0, "{document}{stderr}");
    let (file, other) = (kept.join(".git"), setup.root().join("leads"));
    write_text(&other, &leads);
    // git finds no repository in a folder whose file `.git` leads nowhere.
    let nowhere = || write_text(&file, "gitdir: missing\n");
    nowhere();
    let named = kept.display().to_string();
    let change = format!("cp '{}' '{}'", other.display(), file.display());
    let commands: [&[&str]; 3] = [
        &["new", "next", "--from", &named, "--dry-run"],
        &["new", "next", "--repo", &named, "--dry-run"],
        &[
            "add",
            "--workspace",
            "second",
            "--repo",
            &named,
            "--as",
            "next",
            "--dry-run",
        ],
    ];
    for command in commands {
        let printed = changed_before_each(&setup, command, (&change, ":"), &nowhere);
        let (last, changed) = printed.split_last().unwrap();
        assert!(last.contains("mxv::repository::not_found"), "{last}");
        for text in changed {
            let refused = text.contains("mxv::repository::inside_checkout")
                || text.contains("mxv::repository::not_found");
            assert!(refused, "{command:?}: {text}");
        }
    }
    write_text(&file, &own);
    let (exit, document, stderr) = setup.json(commands[1]);
    assert_eq!(exit, 0, "{document}{stderr}");
}

/// The three commands, for the repository in the folder `named`.
fn commands(named: &str) -> [Vec<&str>; 3] {
    [
        vec!["definition", "--repo", named],
        vec!["new", "next", "--repo", named, "--dry-run"],
        vec![
            "add",
            "--workspace",
            "second",
            "--repo",
            named,
            "--as",
            "next",
            "--dry-run",
        ],
    ]
}

/// Makes the workspace `second` of the repository of [`workspace`].
fn second(setup: &Setup) {
    let (exit, document, stderr) = setup.json(&["new", "second", "--repo", "app"]);
    assert_eq!(exit, 0, "{document}{stderr}");
}

#[test]
fn a_folder_that_is_a_link_to_the_checkout_for_a_moment_is_not_read() {
    let setup = Setup::new();
    let checkout = workspace(&setup);
    second(&setup);
    git(&checkout, &["remote", "set-url", "origin", LIB_URL]);
    let folder = lib(&setup, "workspaces/fix/app/target/r");
    with_filter(&setup, &folder);
    let (link, aside) = (checkout.join("target/l"), checkout.join("target/t"));
    symlink(&checkout, &link).unwrap();
    let swap = format!(
        "mv '{folder}' '{aside}'; mv '{link}' '{folder}'; mv '{aside}' '{link}'",
        folder = folder.display(),
        aside = aside.display(),
        link = link.display()
    );
    let back = || {
        if folder.is_symlink() {
            rename(&folder, &aside);
            rename(&link, &folder);
            rename(&aside, &link);
        }
    };
    for command in commands(&folder.display().to_string()) {
        let printed = changed_before_each(&setup, &command, (&swap, &swap), &back);
        let last = printed.last().unwrap();
        assert!(
            last.contains("mxv::repository::inside_checkout"),
            "{command:?} {printed:#?}"
        );
    }
    filter_runs(&setup, &folder);
}

#[test]
fn a_repository_in_the_state_directory_of_phase_is_refused_by_each_of_its_names() {
    let setup = Setup::new();
    let checkout = workspace(&setup);
    second(&setup);
    let folder = lib(&setup, "state/mxv/phase/apps/fix/server/tmp/p");
    with_origin(&setup, &folder);
    let ran = with_filter(&setup, &folder);
    fs::create_dir_all(checkout.join("target")).unwrap();
    let link = checkout.join("target/r");
    symlink(&folder, &link).unwrap();
    let below = folder.join("src");
    write_text(&below.join("notes.txt"), "mine\n");
    for (named, dir) in [
        (link.display().to_string(), None),
        (folder.display().to_string(), None),
        (".".to_owned(), Some(&folder)),
        (".".to_owned(), Some(&link)),
        (".".to_owned(), Some(&below)),
    ] {
        for command in commands(&named) {
            let run = setup.command(&command);
            let run = match dir {
                Some(dir) => run.current_dir(dir),
                None => run,
            };
            let output = run.arg("--json").output().unwrap();
            let text = String::from_utf8(output.stdout).unwrap();
            assert!(!ran.exists(), "{command:?} {dir:?}: {text}");
            let code = "\"code\":\"mxv::repository::inside_state\"";
            assert!(text.contains(code), "{command:?} {dir:?}: {text}");
        }
    }
    filter_runs(&setup, &folder);
}

/// Makes the workspace of [`worktree_and_other`] and the workspace `second`. The
/// worktree's origin is the one on this disk that the checkout has, and the other
/// repository has an origin, a default branch and exclude rules of its own.
fn two_origins(setup: &Setup) -> (PathBuf, String, String) {
    let (kept, own, leads) = worktree_and_other(setup);
    let url = setup.root().join("origin.git").display().to_string();
    git(&kept, &["remote", "set-url", "origin", &url]);
    let other = setup.root().join("other");
    with_origin(setup, &other);
    let trunk = ["update-ref", "refs/remotes/origin/trunk", "HEAD"];
    git(&other, &trunk);
    let head = "refs/remotes/origin/HEAD";
    git(&other, &["symbolic-ref", head, "refs/remotes/origin/trunk"]);
    git(&other, &["remote", "set-url", "origin", &origin(setup)]);
    write_text(&other.join(".git/info/exclude"), "other-rule\n");
    second(setup);
    (kept, own, leads)
}

#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test reads a file that git wrote"
)]
fn each_command_reads_the_origin_and_the_rules_of_the_repository_that_it_checked() {
    let setup = Setup::new();
    let (kept, own, leads) = two_origins(&setup);
    let (file, other) = (kept.join(".git"), setup.root().join("leads"));
    write_text(&other, &leads);
    let named = kept.display().to_string();
    let change = format!("cp '{}' '{}'", other.display(), file.display());
    let back = || write_text(&file, &own);
    let refused = |text: &String| text.contains("mxv::repository::inside_checkout");
    let mut dry = commands(&named)[1..].to_vec();
    dry.push(vec!["new", "next", "--from", &named, "--dry-run"]);
    for command in dry {
        let printed = changed_before_each(&setup, &command, (&change, ":"), &back);
        let last = printed.last().unwrap();
        let first = printed.iter().position(|text| !refused(text)).unwrap();
        for text in &printed[first..] {
            assert_eq!(text, last, "{command:?}");
        }
        // The same command without `--dry-run`, with the first change that it takes.
        let at = (first + 1).to_string();
        if command.contains(&"--from") {
            continue;
        }
        let real: Vec<&str> = (command.iter().copied())
            .filter(|word| *word != "--dry-run")
            .collect();
        write_text(&setup.root().join("count"), "");
        let path = format!("{}:{PATH}", setup.root().join("programs").display());
        let run = setup
            .command(&real)
            .env("AT", &at)
            .env("PATH", path)
            .output();
        let run = run.unwrap();
        assert!(run.status.success(), "{run:?}");
        fs::remove_dir(setup.root().join("count.done")).unwrap();
        fs::remove_dir(setup.root().join("count.began")).unwrap();
        let _ = fs::remove_dir(setup.root().join("count.after"));
        back();
        let folder = if real[0] == "new" {
            "next/x"
        } else {
            "second/next"
        };
        let made = setup.root().join("workspaces").join(folder);
        let url = git(&made, &["remote", "get-url", "origin"]);
        assert!(url.trim().ends_with("/origin.git"), "{url}");
        let rules = made.join(".git/info/exclude");
        let rules = fs::read_to_string(rules).unwrap_or_default();
        assert!(!rules.contains("other-rule"), "{rules}");
        if real[0] == "new" {
            let (exit, document, stderr) =
                setup.json(&["remove", "next", "--force", "--delete-unmerged", "--yes"]);
            assert_eq!(exit, 0, "{document}{stderr}");
        }
    }
    write_text(&file, &leads);
    filter_runs(&setup, &kept);
}

#[test]
fn a_definition_names_the_service_of_the_repository_that_it_checked() {
    let setup = Setup::new();
    let (kept, own, leads) = worktree_and_other(&setup);
    let url = "https://github.com/acme/app.git";
    git(&kept, &["remote", "set-url", "origin", url]);
    let (file, other) = (kept.join(".git"), setup.root().join("leads"));
    write_text(&other, &leads);
    let named = kept.display().to_string();
    let change = format!("cp '{}' '{}'", other.display(), file.display());
    let command = ["definition", "--repo", &named];
    let back = || write_text(&file, &own);
    let printed = changed_before_each(&setup, &command, (&change, ":"), &back);
    let last = printed.last().unwrap();
    assert!(last.contains("github.com/acme/app"), "{last}");
    for text in &printed {
        let refused = text.contains("mxv::repository::inside_checkout");
        assert!(refused || text == last, "{text}");
    }
}

#[test]
fn a_new_checkout_says_why_it_took_no_ignored_folder() {
    let setup = Setup::new();
    let (kept, _, _) = two_origins(&setup);
    let aside = setup.root().join("aside");
    let named = kept.display().to_string();
    let [_, new, _] = commands(&named);
    let warning = |text: &str| {
        let document: serde_json::Value = serde_json::from_str(text).unwrap();
        document["data"][0]["clone_warning"]
            .as_str()
            .or(document["data"]["clone_warning"].as_str())
            .map(str::to_owned)
    };
    let gone = format!("mv '{}' '{}'", kept.display(), aside.display());
    let printed = changed_before_each(&setup, &new, (&gone, ":"), &|| rename(&aside, &kept));
    let said: Vec<String> = printed.iter().filter_map(|text| warning(text)).collect();
    assert!(!said.is_empty(), "{printed:?}");
    let printed = changed_before_each(&setup, &new, ("exit 9", ":"), &|| {});
    let failed: Vec<String> = printed.iter().filter_map(|text| warning(text)).collect();
    assert!(!failed.is_empty(), "{printed:?}");
    for text in said.iter().chain(&failed) {
        assert!(!text.contains("another repository"), "{text}");
    }
    assert!(said.iter().any(|text| text.contains(&named)), "{said:?}");
}
