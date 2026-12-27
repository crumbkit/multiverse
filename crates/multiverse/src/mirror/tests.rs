use std::path::Path;

use super::{Origin, RepoOrigin, redacted};
use crate::repo_url::{RepoUrl, RepoUrlError};

fn key(url: &str) -> String {
    super::key(url, Path::new("/home/someone/app"))
        .unwrap()
        .display()
        .to_string()
}

/// Returns the origin of a repository at `repository` whose config holds
/// `url`.
fn origin(url: &str, repository: &str) -> Option<Origin> {
    Origin::of(RepoUrl::from_remote(url).unwrap(), Path::new(repository))
}

#[test]
fn an_https_url_and_an_ssh_url_of_one_repository_share_a_mirror() {
    assert_eq!(
        key("https://github.com/acme/app.git"),
        "github.com/acme/app.git"
    );
    assert_eq!(key("git@github.com:acme/app"), "github.com/acme/app.git");
    assert_eq!(
        key("ssh://git@github.com/acme/app.git/"),
        "github.com/acme/app.git"
    );
    assert_eq!(
        key("https://GitHub.com/acme/app"),
        "github.com/acme/app.git"
    );
}

#[test]
fn a_port_and_a_user_name_keep_the_host_apart_only_by_the_port() {
    assert_eq!(
        key("ssh://deploy@git.example.com:2222/team/app.git"),
        "git.example.com%3A2222/team/app.git"
    );
}

#[test]
fn a_local_path_is_resolved_against_the_repository_and_kept_under_local() {
    let origin = origin("../origin.git", "/srv/work/app").unwrap();
    assert_eq!(origin.url.url().to_string(), "/srv/work/origin.git");
    assert_eq!(origin.url.for_git(), "/srv/work/origin.git");
    assert_eq!(
        origin.key.display().to_string(),
        "local/srv/work/origin.git.git"
    );
    let origin = self::origin("file:///srv/repos/app", "/x").unwrap();
    assert_eq!(origin.key.display().to_string(), "local/srv/repos/app.git");
}

#[test]
fn a_component_that_could_leave_the_mirror_directory_is_encoded() {
    assert_eq!(
        key("https://example.com/a/%2e%2e/b"),
        "example.com/a/%252e%252e/b.git"
    );
    assert_eq!(
        key("https://example.com/./.hidden/b"),
        "example.com/%2Ehidden/b.git"
    );
    assert_eq!(key("https://example.com/a b/c"), "example.com/a%20b/c.git");
}

#[test]
fn two_urls_that_differ_never_share_a_mirror_by_encoding() {
    assert_ne!(
        key("https://example.com/a-b/c"),
        key("https://example.com/a/b-c")
    );
    assert_ne!(
        key("https://example.com/a%2Fb"),
        key("https://example.com/a/b")
    );
}

#[test]
fn a_url_without_a_path_is_refused() {
    assert!(super::key("https://example.com", Path::new("/x")).is_none());
    assert!(super::key("", Path::new("/x")).is_none());
}

#[test]
fn a_local_path_with_git_and_one_without_have_mirrors_of_their_own() {
    assert_ne!(key("/srv/repos/app"), key("/srv/repos/app.git"));
}

#[test]
fn a_local_path_through_a_link_shares_the_mirror_of_its_target() {
    let dir = tempfile::tempdir().unwrap();
    let real = dir.path().canonicalize().unwrap().join("real");
    std::fs::create_dir(&real).unwrap();
    let link = dir.path().join("link");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let through_link = origin(link.to_str().unwrap(), "/x").unwrap();
    let direct = origin(real.to_str().unwrap(), "/x").unwrap();
    assert_eq!(through_link.key, direct.key);
}

#[test]
fn the_default_port_of_a_scheme_is_left_out_of_the_key() {
    assert_eq!(
        key("ssh://git@github.com:22/acme/app"),
        key("git@github.com:acme/app")
    );
    assert_eq!(
        key("https://github.com:443/acme/app"),
        key("https://github.com/acme/app")
    );
}

#[test]
fn the_case_of_a_path_is_kept_because_a_host_may_tell_it_apart() {
    assert_eq!(
        key("https://example.com/Acme/App"),
        "example.com/Acme/App.git"
    );
}

#[test]
fn a_directory_of_one_mirror_never_holds_another_mirror_or_its_lock() {
    assert_eq!(
        key("https://example.com/a.git/b"),
        "example.com/a%2Egit/b.git"
    );
    assert_eq!(
        key("https://example.com/a.git.lock/b"),
        "example.com/a.git%2Elock/b.git"
    );
}

#[test]
fn credentials_in_a_url_are_left_out_wherever_it_is_shown() {
    assert_eq!(
        redacted("https://someone:token@example.com/acme/app.git"),
        "https://example.com/acme/app.git"
    );
    assert_eq!(
        redacted("fatal: unable to access 'https://someone:token@example.com/a/': timed out"),
        "fatal: unable to access 'https://example.com/a/': timed out"
    );
    assert_eq!(
        redacted("git@github.com:acme/app"),
        "git@github.com:acme/app"
    );
    assert_eq!(redacted("/srv/repos/app"), "/srv/repos/app");
}

#[test]
fn a_login_without_a_scheme_is_left_out_when_it_holds_a_password() {
    assert_eq!(
        redacted("fatal: no 'someone:token@example.com' or a:b@c@example.com: https://x:y@h/a"),
        "fatal: no 'example.com' or example.com: https://h/a"
    );
    for kept in ["git@example.com:team/a@b", "/srv/a:b@c/app", "git@h: no"] {
        assert_eq!(redacted(kept), kept);
    }
}

#[test]
fn the_host_of_an_ssh_url_and_of_an_scp_like_url_is_the_name_after_the_user() {
    assert_eq!(
        super::host_of("deploy:secret@Git.Example.com:22", Some("22")),
        "git.example.com"
    );
    assert_eq!(
        super::host_of("git@git.example.com:2222", Some("22")),
        "git.example.com:2222"
    );
    let (authority, path) = super::scp_like("git@GitHub.com:acme/app.git").unwrap();
    assert_eq!(super::host_of(authority, None), "github.com");
    assert_eq!(path, "acme/app.git");
}

#[test]
fn a_git_url_names_an_origin_with_the_folder_and_mirror_of_its_last_component() {
    for url in [
        "https://github.com/acme/dispatcher",
        "https://github.com/acme/dispatcher.git",
        "git@github.com:acme/dispatcher.git",
        "ssh://git@github.com/acme/dispatcher",
    ] {
        let origin = RepoOrigin::parse(url).unwrap();
        assert_eq!(origin.to_string(), url);
        assert_eq!(origin.folder().as_deref(), Some("dispatcher"), "{url}");
        assert_eq!(origin.url(None).to_string(), url);
        assert_eq!(
            origin.key().display().to_string(),
            "github.com/acme/dispatcher.git",
            "{url}"
        );
    }
    let local = RepoOrigin::parse("file:///srv/repos/dispatcher.git").unwrap();
    assert_eq!(local.folder().as_deref(), Some("dispatcher"));
}

#[test]
fn a_short_form_is_fetched_over_ssh_unless_its_mirror_records_another_url() {
    let origin = RepoOrigin::parse("github.com/acme/dispatcher").unwrap();
    assert_eq!(origin.folder().as_deref(), Some("dispatcher"));
    assert_eq!(
        origin.key().display().to_string(),
        "github.com/acme/dispatcher.git"
    );
    assert_eq!(origin.to_string(), "github.com/acme/dispatcher");
    assert_eq!(
        origin.url(None).to_string(),
        "ssh://git@github.com/acme/dispatcher"
    );
    assert_eq!(
        origin
            .url(Some("https://github.com/acme/dispatcher".to_owned()))
            .to_string(),
        "https://github.com/acme/dispatcher"
    );
    assert_eq!(
        origin
            .url(Some("https://github.com/acme/dispatcher?s3cret".to_owned()))
            .to_string(),
        "ssh://git@github.com/acme/dispatcher"
    );
    let with_git = RepoOrigin::parse("GitHub.com/acme/dispatcher.git").unwrap();
    assert_eq!(with_git.key(), origin.key());
    assert_eq!(
        with_git.url(None).to_string(),
        "ssh://git@github.com/acme/dispatcher.git"
    );
}

#[test]
fn a_url_names_its_own_origin_even_when_its_mirror_records_another() {
    let origin = RepoOrigin::parse("https://github.com/acme/dispatcher").unwrap();
    assert_eq!(
        origin
            .url(Some("ssh://git@github.com/acme/dispatcher".to_owned()))
            .to_string(),
        "https://github.com/acme/dispatcher"
    );
}

#[test]
fn a_value_that_is_neither_a_url_nor_a_short_form_names_no_origin() {
    for text in [
        "app",
        "src/app",
        "./acme.d/app/x",
        "../acme.d/app/x",
        "/srv/acme.d/app",
        "github.com/acme",
        "github.com//acme",
        "~/github.com/acme/app",
        "https://github.com",
        "",
    ] {
        assert_eq!(
            RepoOrigin::parse(text),
            Err(RepoUrlError::Malformed),
            "{text}"
        );
    }
}

#[test]
fn an_origin_that_holds_a_backtick_is_refused_in_every_form() {
    for text in [
        "github.com/acme/a`b",
        "https://github.com/acme/a`b",
        "ssh://git@github.com/acme/a`b.git",
        "git@github.com:acme/a`b.git",
        "file:///srv/repos/a`b.git",
    ] {
        assert_eq!(
            RepoOrigin::parse(text),
            Err(RepoUrlError::Character),
            "{text}"
        );
    }
}

#[test]
fn a_value_that_starts_with_a_dash_is_refused_before_git_reads_it_as_an_option() {
    for text in ["--upload-pack=touch:x", "-x:y", "-github.com/acme/app"] {
        assert_eq!(RepoOrigin::parse(text), Err(RepoUrlError::Option), "{text}");
    }
}

#[test]
fn a_short_form_with_a_query_or_an_at_sign_is_refused_and_without_them_is_accepted() {
    assert_eq!(
        RepoOrigin::parse("github.com/acme/app?token=s3cret"),
        Err(RepoUrlError::Query)
    );
    assert_eq!(
        RepoOrigin::parse("github.com/acme/s3cret@x.example/app"),
        Err(RepoUrlError::UserInfo)
    );
    assert!(RepoOrigin::parse("github.com/acme/app").is_ok());
}

#[test]
fn a_url_with_a_password_is_refused_and_an_ssh_url_with_its_user_is_accepted() {
    for text in [
        "https://u:s3cret@github.com/acme/ledger",
        "someone:s3cret@github.com:acme/ledger",
        "ssh://github.com/acme/ledger/https://u:s3cret@x.example/y",
    ] {
        assert_eq!(
            RepoOrigin::parse(text),
            Err(RepoUrlError::UserInfo),
            "{text}"
        );
    }
    for text in [
        "ssh://git@github.com/acme/ledger",
        "git@github.com:acme/ledger",
    ] {
        assert_eq!(RepoOrigin::parse(text).unwrap().to_string(), text);
    }
}

#[test]
fn an_origin_key_names_the_host_and_path_without_a_user_a_password_or_git() {
    for url in [
        "https://github.com/acme/dispatcher.git",
        "git@github.com:acme/dispatcher.git",
        "ssh://git@github.com:22/acme/dispatcher",
        "github.com/acme/dispatcher",
    ] {
        let origin = RepoOrigin::parse(url).unwrap();
        assert_eq!(
            origin.origin_key().as_deref(),
            Some("github.com/acme/dispatcher"),
            "{url}"
        );
    }
}

#[test]
fn a_file_url_has_no_origin_key_because_it_names_no_hosted_repository() {
    let dir = tempfile::tempdir().unwrap();
    let bare = dir.path().join("dispatcher.git");
    std::fs::create_dir_all(&bare).unwrap();
    for url in [
        format!("file://{}", bare.display()),
        format!("FILE://{}", bare.display()),
    ] {
        let origin = RepoOrigin::parse(&url).unwrap();
        assert_eq!(origin.origin_key(), None, "{url}");
    }
}

#[test]
fn an_origin_with_a_query_a_fragment_or_a_credential_in_its_path_has_no_origin_key() {
    for url in [
        "https://github.com/acme/harness.git?access_token=FAKETOKEN123",
        "https://github.com/acme/harness.git#FAKEFRAG111",
        "https://github.com/acme/dispatcher?private_token=FAKETOKEN789",
        "ssh://git@github.com/acme/harness.git?FAKEQUERY222",
        "git:FAKEPASS456@github.com:acme/harness.git",
        "https://bob:ab/FAKESLASH@github.com/acme/harness.git",
        "https://github.com/acme/FAKECOLON:333/harness.git",
    ] {
        let key = RepoOrigin::parse(url)
            .ok()
            .and_then(|origin| origin.origin_key());
        assert_eq!(key, None, "{url}");
    }
}

#[test]
fn an_origin_whose_scheme_is_not_ssh_git_http_or_https_has_no_origin_key() {
    for url in [
        "op://acme-vault/acme-item/field",
        "ftp://files.acme.example/acme/harness.git",
    ] {
        let key = RepoOrigin::parse(url)
            .ok()
            .and_then(|origin| origin.origin_key());
        assert_eq!(key, None, "{url}");
    }
}

#[test]
fn an_origin_of_each_hosted_scheme_has_its_origin_key() {
    for url in [
        "http://github.com/acme/dispatcher.git",
        "git://github.com/acme/dispatcher.git",
        "HTTPS://github.com/acme/dispatcher",
        "ssh://github.com/acme/dispatcher",
    ] {
        let origin = RepoOrigin::parse(url).unwrap();
        assert_eq!(
            origin.origin_key().as_deref(),
            Some("github.com/acme/dispatcher"),
            "{url}"
        );
    }
}

#[test]
fn an_origin_whose_path_holds_a_path_parameter_or_a_percent_escape_has_no_origin_key() {
    for url in [
        "https://github.com/acme/h12;FAKESECRET12",
        "https://github.com/acme/h12%3BFAKESECRET13",
        "git@github.com:acme/h12;FAKESECRET14.git",
    ] {
        let key = RepoOrigin::parse(url)
            .ok()
            .and_then(|origin| origin.origin_key());
        assert_eq!(key, None, "{url}");
    }
}

/// Every URL form that the tests above name, with the mirror key it has on
/// disk and the origin key that a need or a deployed table matches. A
/// change to how mxv reads a URL must leave this table as it is, because a
/// mirror whose key moved would be fetched again under a new directory.
const KEYS: [(&str, &str, Option<&str>); 22] = [
    (
        "https://github.com/acme/app.git",
        "github.com/acme/app.git",
        Some("github.com/acme/app"),
    ),
    (
        "git@github.com:acme/app",
        "github.com/acme/app.git",
        Some("github.com/acme/app"),
    ),
    (
        "ssh://git@github.com/acme/app.git/",
        "github.com/acme/app.git",
        Some("github.com/acme/app"),
    ),
    (
        "https://GitHub.com/acme/app",
        "github.com/acme/app.git",
        Some("github.com/acme/app"),
    ),
    (
        "ssh://deploy@git.example.com:2222/team/app.git",
        "git.example.com%3A2222/team/app.git",
        Some("git.example.com%3A2222/team/app"),
    ),
    (
        "ssh://git@github.com:22/acme/app",
        "github.com/acme/app.git",
        Some("github.com/acme/app"),
    ),
    (
        "https://github.com:443/acme/app",
        "github.com/acme/app.git",
        Some("github.com/acme/app"),
    ),
    (
        "http://github.com:80/acme/app",
        "github.com/acme/app.git",
        Some("github.com/acme/app"),
    ),
    (
        "git://github.com:9418/acme/app",
        "github.com/acme/app.git",
        Some("github.com/acme/app"),
    ),
    (
        "git+ssh://git@github.com/acme/app",
        "github.com/acme/app.git",
        None,
    ),
    (
        "ssh+git://git@github.com/acme/app",
        "github.com/acme/app.git",
        None,
    ),
    (
        "HTTPS://github.com/acme/dispatcher",
        "github.com/acme/dispatcher.git",
        Some("github.com/acme/dispatcher"),
    ),
    (
        "https://example.com/Acme/App",
        "example.com/Acme/App.git",
        Some("example.com/Acme/App"),
    ),
    (
        "https://example.com/a.git/b",
        "example.com/a%2Egit/b.git",
        Some("example.com/a%2Egit/b"),
    ),
    (
        "https://example.com/a.git.lock/b",
        "example.com/a.git%2Elock/b.git",
        Some("example.com/a.git%2Elock/b"),
    ),
    (
        "https://example.com/./.hidden/b",
        "example.com/%2Ehidden/b.git",
        Some("example.com/%2Ehidden/b"),
    ),
    (
        "https://example.com/a b/c",
        "example.com/a%20b/c.git",
        Some("example.com/a%20b/c"),
    ),
    (
        "https://example.com/a-b/c",
        "example.com/a-b/c.git",
        Some("example.com/a-b/c"),
    ),
    (
        "git@GitHub.com:acme/app.git",
        "github.com/acme/app.git",
        Some("github.com/acme/app"),
    ),
    ("/srv/repos/app", "local/srv/repos/app.git", None),
    ("/srv/repos/app.git", "local/srv/repos/app.git.git", None),
    ("file:///srv/repos/app", "local/srv/repos/app.git", None),
];

/// Returns the mirror key of `url`, the origin of a repository at
/// `/home/someone/app`, as a clone of that repository keys its mirror.
fn pinned_mirror_key(url: &str) -> String {
    origin(url, "/home/someone/app")
        .unwrap()
        .key
        .display()
        .to_string()
}

/// Returns the origin key of `url` when a person names it, or `None`.
fn pinned_origin_key(url: &str) -> Option<String> {
    RepoOrigin::parse(url)
        .ok()
        .and_then(|origin| origin.origin_key())
}

#[test]
fn every_url_form_keeps_its_mirror_key_and_its_origin_key() {
    for (url, mirror, origin) in KEYS {
        assert_eq!(pinned_mirror_key(url), mirror, "{url}");
        assert_eq!(pinned_origin_key(url).as_deref(), origin, "{url}");
    }
}

#[test]
fn a_url_with_a_password_keeps_the_mirror_key_of_the_url_without_it() {
    for (with, without) in [
        (
            "https://someone:token@github.com/acme/app.git",
            "https://github.com/acme/app.git",
        ),
        (
            "ssh://git:secret@github.com/acme/app",
            "ssh://git@github.com/acme/app",
        ),
    ] {
        assert_eq!(
            pinned_mirror_key(with),
            pinned_mirror_key(without),
            "{with}"
        );
    }
}

#[test]
fn an_origin_says_whether_it_names_an_ssh_user_other_than_git_and_prints_without_it() {
    for (given, without) in [
        (
            "ssh://deploy@github.com/acme/app",
            "ssh://github.com/acme/app",
        ),
        ("deploy@github.com:acme/app.git", "github.com:acme/app.git"),
        (
            "git+ssh://deploy@github.com:2222/acme/app",
            "git+ssh://github.com:2222/acme/app",
        ),
        ("ssh+git://Git@github.com/a/b", "ssh+git://github.com/a/b"),
        (
            "ssh://%67it@github.com/acme/app",
            "ssh://github.com/acme/app",
        ),
    ] {
        let origin = RepoOrigin::parse(given).unwrap();
        assert!(origin.names_another_user(), "{given}");
        assert_eq!(origin.without_another_user(), without, "{given}");
    }
    for given in [
        "github.com/acme/app",
        "git@github.com:acme/app",
        "ssh://git@github.com/acme/app",
        "ssh://github.com/acme/app",
        "https://github.com/acme/app",
        "file:///srv/app.git",
    ] {
        let origin = RepoOrigin::parse(given).unwrap();
        assert!(!origin.names_another_user(), "{given}");
        assert_eq!(origin.without_another_user(), given);
    }
}

#[test]
fn the_short_form_of_an_origin_names_the_same_mirror_and_no_scheme_or_user() {
    for (given, short) in [
        ("github.com/acme/app", Some("github.com/acme/app")),
        ("GitHub.com/acme/app.git", Some("GitHub.com/acme/app.git")),
        (
            "https://github.com/acme/app.git",
            Some("github.com/acme/app"),
        ),
        ("git@github.com:acme/app", Some("github.com/acme/app")),
        (
            "ssh://deploy@GitHub.com:22/acme/app",
            Some("github.com/acme/app"),
        ),
        (
            "git+ssh://deploy@github.com/acme/app",
            Some("github.com/acme/app"),
        ),
        (
            "ssh+git://deploy@github.com/acme/app",
            Some("github.com/acme/app"),
        ),
        (
            "http://github.com/acme/x%20y/app",
            Some("github.com/acme/x%20y/app"),
        ),
        (
            "http://github.com/acme/x;y/app",
            Some("github.com/acme/x;y/app"),
        ),
        (
            "http://github.com/acme/x:y/app",
            Some("github.com/acme/x:y/app"),
        ),
        ("http://github.com/a.git/app", Some("github.com/a.git/app")),
        ("https://github.com:8443/acme/app", None),
        ("https://code/acme/app", None),
        ("https://github.com/app", None),
        ("file:///srv/acme.d/app.git", None),
    ] {
        let origin = RepoOrigin::parse(given).unwrap();
        assert_eq!(origin.short_form().as_deref(), short, "{given}");
        let mirrors = Path::new("/mirrors");
        let mirror = origin.mirror_in(mirrors);
        let of_mirror = RepoOrigin::short_form_of_mirror(&mirror, mirrors);
        assert_eq!(of_mirror.is_some(), short.is_some(), "{given}");
        for text in [short, of_mirror.as_deref()].into_iter().flatten() {
            let named = RepoOrigin::parse(text).unwrap();
            assert_eq!(named.mirror_in(mirrors), mirror, "{given}: {text}");
        }
    }
    let elsewhere = Path::new("/elsewhere/github.com/acme/app.git");
    let short = RepoOrigin::short_form_of_mirror(elsewhere, Path::new("/mirrors"));
    assert_eq!(short, None);
}

/// Makes the mirror of `origin` below `mirrors` as a finished fetch leaves it,
/// with `address` as the one that a person chose.
fn fetched(mirrors: &Path, origin: &str, address: Option<&str>) {
    let mirror = RepoOrigin::parse(origin).unwrap().mirror_in(mirrors);
    std::fs::create_dir_all(&mirror).unwrap();
    let git = |args: &[&str]| crate::testing::git(&mirror, args);
    git(&["init", "--quiet", "--bare"]);
    if let Some(address) = address {
        git(&["config", "mxv.origin", address]);
    }
    crate::store::replace_file(&mirror.join("FETCH_HEAD"), b"").unwrap();
}

#[test]
fn an_origin_is_found_by_the_whole_last_part_of_its_path_once_a_person_fetched_it() {
    let dir = tempfile::tempdir().unwrap();
    let mirrors = dir.path().join("mirrors");
    let named = |name: &str| RepoOrigin::fetched_named(name, &mirrors).unwrap();
    assert!(named("app").is_empty(), "no mirror is there yet");
    for (origin, address) in [
        ("github.com/b/app", Some("https://github.com/b/app")),
        ("github.com/a/app", Some("ssh://deploy@github.com/a/app")),
        (
            "gitlab.example/team/sub/app",
            Some("gitlab.example:team/sub/app"),
        ),
        (
            "github.com/a.git/deep",
            Some("https://github.com/a.git/deep"),
        ),
        // A committed file named it, so no person chose its address.
        ("github.com/c/app", None),
        // The address is another repository's, or one that mxv refuses.
        ("github.com/d/app", Some("https://github.com/d/other")),
        ("github.com/e/app", Some("ext::sh -c id")),
    ] {
        fetched(&mirrors, origin, address);
    }
    assert_eq!(
        named("app"),
        [
            "github.com/a/app",
            "github.com/b/app",
            "gitlab.example/team/sub/app"
        ]
    );
    assert_eq!(named("deep"), ["github.com/a.git/deep"]);
    for name in ["ap", "App", "app.git", "a/app", "a", "..", ""] {
        assert!(named(name).is_empty(), "{name}");
    }
}

#[test]
fn a_lookup_among_more_than_a_thousand_directories_gives_no_answer() {
    let dir = tempfile::tempdir().unwrap();
    let mirrors = dir.path();
    let find = || RepoOrigin::fetched_named("app", mirrors);
    // The mirror directory and the host's are the first two of them.
    for owner in 0..998 {
        std::fs::create_dir_all(mirrors.join(format!("github.com/o{owner}"))).unwrap();
    }
    assert_eq!(find(), Some(Vec::new()));
    std::fs::create_dir(mirrors.join("github.com/last")).unwrap();
    assert_eq!(find(), None);
}

#[test]
fn an_origin_of_the_name_that_no_short_form_names_gives_no_answer() {
    for origin in [
        "https://github.com:8443/a/app",
        "https://code/a/app",
        "file:///srv/app",
        "file:///srv/app.git",
    ] {
        let dir = tempfile::tempdir().unwrap();
        fetched(
            dir.path(),
            "github.com/a/app",
            Some("https://github.com/a/app"),
        );
        fetched(
            dir.path(),
            "github.com/a/other",
            Some("https://github.com/a/other"),
        );
        fetched(dir.path(), origin, None);
        let find = |name: &str| RepoOrigin::fetched_named(name, dir.path());
        assert_eq!(find("app").unwrap(), ["github.com/a/app"], "{origin}");
        let mirror = RepoOrigin::parse(origin).unwrap().mirror_in(dir.path());
        crate::testing::git(&mirror, &["config", "mxv.origin", origin]);
        assert_eq!(find("app"), None, "{origin}");
        assert_eq!(find("other").unwrap(), ["github.com/a/other"], "{origin}");
    }
}

#[test]
fn a_config_that_git_cannot_read_is_not_one_without_an_address() {
    let dir = tempfile::tempdir().unwrap();
    fetched(dir.path(), "github.com/a/app", None);
    let find = || RepoOrigin::fetched_named("app", dir.path());
    assert_eq!(find(), Some(Vec::new()));
    let mirror = dir.path().join("github.com/a/app.git");
    crate::testing::write(mirror.join("config"), "[broken");
    assert_eq!(find(), None);
}
