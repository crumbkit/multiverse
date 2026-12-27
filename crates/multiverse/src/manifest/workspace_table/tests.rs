//! The tests of the `[workspace]` table: what it takes, what it refuses with
//! which line, and that it changes nothing about the manifest that holds it.

use std::fmt::Write as _;
use std::path::Path;

use super::{MOST_REPOS, repos};
use crate::host::ManifestNames;
use crate::manifest::{MOST_MANIFEST_BYTES, Manifest, ManifestError, ManifestProblem};
use crate::mirror::RepoOrigin;

/// The name that an error gives the file of these tests.
const FILE: &str = "github.com/acme/dev@0123:mxv.toml";

fn read(text: &str) -> Result<Option<Vec<RepoOrigin>>, ManifestError> {
    let own = Path::new("github.com/acme/dev.git");
    repos(text, Path::new(FILE), own, &ManifestNames::MXV)
}

/// Returns a table that lists `entries`, with each entry on a line of its
/// own, so the first one stands on line 3.
fn listing(entries: &[&str]) -> String {
    let mut text = "[workspace]\nrepos = [\n".to_owned();
    for entry in entries {
        writeln!(text, "  {},", toml::Value::from(*entry)).unwrap();
    }
    text.push_str("]\n");
    text
}

fn listed(entries: &[&str]) -> Vec<String> {
    let origins = read(&listing(entries)).unwrap().unwrap();
    origins.iter().map(ToString::to_string).collect()
}

/// Returns the line and the text of the refusal of `text` as an invalid
/// manifest.
fn refused(text: &str) -> (Option<usize>, String) {
    let error = read(text).unwrap_err();
    let ManifestProblem::Invalid { message } = &error.problem else {
        panic!("{error}");
    };
    (error.line, message.clone())
}

#[test]
fn a_table_gives_its_origins_in_the_order_listed() {
    let entries = [
        "github.com/acme/web",
        "https://github.com/acme/auth.git",
        "git@github.com:acme/billing.git",
        "ssh://git@git.example.invalid:2222/acme/infra",
    ];
    assert_eq!(listed(&entries), entries);
}

#[test]
fn a_manifest_without_the_table_lists_nothing_and_an_empty_list_is_told_apart() {
    assert_eq!(read("").unwrap(), None);
    assert_eq!(read("version = 1\n[app]\nname = \"a\"\n").unwrap(), None);
    assert_eq!(read("[workspace]\nrepos = []\n").unwrap(), Some(Vec::new()));
}

#[test]
fn an_entry_that_is_no_hosted_origin_is_refused_with_its_line_and_none_of_its_text() {
    for entry in [
        "/srv/hidden",
        "../hidden",
        "./hidden",
        "hidden",
        "~/hidden",
        "",
        "file:///srv/hidden",
        "FILE:///srv/hidden",
        "--upload-pack=hidden",
        "-upload-pack=hidden",
        "ssh://-oProxyCommand=hidden/acme/app",
        "ext::sh -c hidden",
        "ext::ssh://git@github.com/acme/hidden",
        "ftp://github.com/acme/hidden",
        "https://someone:hidden@github.com/acme/app",
        "https://hidden@github.com/acme/app",
        "someone:hidden@github.com/acme/app",
        "ssh://git:hidden@github.com/acme/app",
        "github.com/acme/hidden?x=1",
        "https://github.com/acme/app?token=hidden",
        "https://github.com/acme/app#hidden",
        "https://github.com/acme/app;hidden",
        "https://github.com/acme/app%2Fhidden",
        "github.com/acme/`hidden`",
        "github.com/acme/hidden\u{1b}[2J",
        "github.com/acme/hidden\u{202e}",
        "github.com/acme/hidden\n",
        "github.com/acme/web,/srv/hidden",
        "https://github.com/acme/web,/srv/hidden",
        "git@github.com:acme/web,/srv/hidden",
        "github.com/../hidden",
        "github.com/acme/./hidden",
        "https://github.com/../hidden/app",
        "git@github.com:../hidden/app",
        "http://github.com/acme/hidden",
        "HTTP://github.com/acme/hidden",
        "git://github.com/acme/hidden",
        "hidden@github.com:acme/app",
        "ssh://hidden@github.com/acme/app",
        "ssh://hidden@github.com:2222/acme/app",
    ] {
        let error = read(&listing(&["github.com/acme/web", entry])).unwrap_err();
        let shown = format!("{error} {error:?}");
        assert!(
            matches!(error.problem, ManifestProblem::Invalid { .. }),
            "{entry:?}: {shown}"
        );
        assert_eq!(error.line, Some(4), "{entry:?}: {shown}");
        assert!(!shown.contains("hidden"), "{entry:?}: {shown}");
        assert!(shown.contains(FILE), "{entry:?}: {shown}");
    }
}

#[test]
fn a_refused_entry_says_what_the_table_takes() {
    assert_eq!(
        refused(&listing(&["../app"])).1,
        "`[workspace]` lists an entry that is not an origin such as `github.com/acme/app`; a committed table may list only origins"
    );
    assert_eq!(
        refused(&listing(&["https://a:b@github.com/acme/app"])).1,
        "`[workspace]` lists a URL that holds a user name or a password; a committed table may list only origins"
    );
}

#[test]
fn a_url_that_git_fetches_without_encryption_says_what_to_write_in_its_place() {
    for entry in ["http://github.com/acme/app", "Git://github.com/acme/app"] {
        assert_eq!(
            refused(&listing(&[entry])).1,
            "`[workspace]` lists an `http://` or `git://` URL, which git fetches without encryption; write the origin with `https://` or `ssh://`, or in the short form, such as `github.com/acme/app`"
        );
    }
}

#[test]
fn an_ssh_origin_names_the_user_git_or_none() {
    for entry in [
        "git@github.com:acme/app",
        "ssh://git@github.com/acme/app",
        "ssh://git@github.com:2222/acme/app",
        "ssh://github.com/acme/app",
    ] {
        let taken = read(&listing(&[entry])).unwrap().unwrap();
        assert_eq!(taken.len(), 1, "{entry}");
    }
    for entry in [
        "deploy@github.com:acme/app",
        "ssh://Git@github.com/acme/app",
        "ssh://%67it@github.com/acme/app",
    ] {
        assert_eq!(
            refused(&listing(&[entry])).1,
            "`[workspace]` lists an SSH origin with a user name other than `git`; write the origin with `git@` or in the short form, such as `github.com/acme/app`; if you reach that host as another user, record your own URL once with `mxv new --repo`",
            "{entry}"
        );
    }
}

#[test]
fn a_repository_listed_twice_is_refused_however_each_entry_spells_it() {
    for second in [
        "github.com/acme/auth",
        "https://GitHub.com/acme/auth.git",
        "git@github.com:acme/auth.git",
        "ssh://git@github.com:22/acme/auth",
    ] {
        assert_eq!(
            refused(&listing(&["github.com/acme/auth", second])),
            (Some(4), format!("`[workspace]` lists \"{second}\" twice"))
        );
    }
}

#[test]
fn the_repository_that_holds_the_table_is_refused_as_an_entry() {
    let (line, message) = refused(&listing(&["https://github.com/acme/dev"]));
    assert_eq!(line, Some(3));
    assert_eq!(
        message,
        "`[workspace]` lists \"https://github.com/acme/dev\", the repository that holds this file, which `--from` checks out first in any case"
    );
}

/// The entries of the longer list are no origins, so the count is checked
/// before any entry is read.
#[test]
fn a_table_takes_32_entries_and_refuses_33_before_it_reads_one() {
    let names: Vec<String> = (0..MOST_REPOS)
        .map(|index| format!("github.com/acme/app-{index}"))
        .collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    assert_eq!(listed(&names).len(), 32);
    assert_eq!(
        refused(&listing(&["../app"; MOST_REPOS + 1])),
        (
            Some(2),
            "`[workspace]` lists 33 repositories, and mxv reads at most 32".to_owned()
        )
    );
}

#[test]
fn a_manifest_over_the_size_limit_is_refused() {
    let mut text = listing(&["github.com/acme/auth"]);
    let size = usize::try_from(MOST_MANIFEST_BYTES).unwrap();
    text.push_str(&"#".repeat(size - text.len()));
    assert!(read(&text).is_ok());
    text.push('#');
    assert_eq!(
        refused(&text),
        (None, "the manifest is larger than 65536 bytes".to_owned())
    );
}

#[test]
fn a_table_of_another_shape_is_refused_and_none_of_its_values_is_printed() {
    for text in [
        "[workspace]\nrepos = \"hidden/value\"\n",
        "[workspace]\nrepos = [1]\n",
        "[workspace]\nrepos = [{ origin = \"hidden/value\" }]\n",
        "[workspace]\n",
        "[[workspace]]\nrepos = [\"hidden/value\"]\n",
        "workspace = \"hidden/value\"\n",
        "[workspace\nrepos = [\"hidden/value\"]\n",
    ] {
        let (line, message) = refused(text);
        assert!(line.is_some(), "{text}");
        assert!(!message.contains("hidden"), "{text}: {message}");
    }
    let error = read("[workspace]\nrepos = []\ndisposable = [\"data/\"]\n").unwrap_err();
    assert_eq!(
        error.problem,
        ManifestProblem::UnknownKey {
            key: Some("disposable".to_owned())
        }
    );
}

/// `mxv add --needed` goes on past a provider's manifest that does not parse,
/// and a broken process of the file is nothing that the list depends on.
#[test]
fn a_fault_in_another_table_does_not_stop_the_list() {
    let text = format!(
        "{}\n[processes.web]\nargv = 1\n",
        listing(&["github.com/acme/auth"])
    );
    assert!(Manifest::parse(&text, Path::new(FILE)).is_err());
    assert_eq!(read(&text).unwrap().unwrap().len(), 1);
}

const APP: &str = r#"
version = 1
ports = ["web"]
disposable = ["web/test-results/"]

[processes.web]
argv = ["npm", "run", "dev"]
ports = { PORT = "web" }
listen = "web"

[secrets.aws]
check = ["aws", "sts", "get-caller-identity"]
sign_in = "aws sso login"

[deployed.auth]
url = "https://auth.acme.example"
"#;

/// The table therefore gives no disposable path, no deployed table, no secret
/// and no unit, whether or not `mxv new --from` would take its entries.
#[test]
fn a_manifest_is_the_same_with_the_table_and_without_it() {
    let path = Path::new("/repo/mxv.toml");
    let without = Manifest::parse(APP, path).unwrap();
    for entries in [&["github.com/acme/auth"][..], &["../app"], &[]] {
        let text = format!("{APP}\n{}", listing(entries));
        assert_eq!(Manifest::parse(&text, path).unwrap(), without, "{text}");
    }
}

#[test]
fn a_table_that_from_refuses_for_its_shape_warns_and_stops_no_other_command() {
    let path = Path::new("/repo/mxv.toml");
    let without = Manifest::parse(APP, path).unwrap();
    let text = format!("{APP}\n[workspace]\nrepo = [\"github.com/acme/auth\"]\n");
    let mut manifest = Manifest::parse(&text, path).unwrap();
    let warnings = std::mem::take(&mut manifest.warnings);
    assert_eq!(manifest, without);
    let [warning] = warnings.as_slice() else {
        panic!("{warnings:?}");
    };
    assert!(warning.contains("`repo`"), "{warning}");
    assert!(
        warning.ends_with("; only `mxv new --from` reads `[workspace]`, and it refuses this table"),
        "{warning}"
    );
}

#[test]
fn a_table_whose_name_is_close_to_workspace_warns() {
    let manifest = Manifest::parse(
        "[workspaces]\nrepos = [\"github.com/acme/auth\"]\n",
        Path::new("/repo/mxv.toml"),
    )
    .unwrap();
    let [warning] = manifest.warnings.as_slice() else {
        panic!("{:?}", manifest.warnings);
    };
    assert!(warning.contains("close to mxv's `workspace`"), "{warning}");
}
