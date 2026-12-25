use super::config::{entries, without_password};
use super::{Entry, Proxy, Scope, Unknown, excluded, of_a_worktree, overrides, unread, url_match};
use crate::git::ssh::with_env;
use crate::testing::{fixture, git};

/// Returns the proxy that `proxy` gives git, or `None` when it gives none.
fn given(proxy: &Proxy) -> Option<String> {
    let [arg] = proxy.args.as_slice() else {
        assert!(proxy.args.is_empty(), "{proxy:?}");
        assert!(proxy.env.is_empty(), "{proxy:?}");
        return None;
    };
    assert_eq!(
        arg.to_str(),
        Some("--config-env=remote.origin.proxy=MXV_GIT_PROXY")
    );
    let [(name, value)] = proxy.env.as_slice() else {
        panic!("{proxy:?}");
    };
    assert_eq!(name, "MXV_GIT_PROXY");
    Some(value.to_str().unwrap().to_owned())
}

fn own(key: &str, value: &str) -> Entry {
    Entry::new(Scope::Repository, key, value)
}

fn theirs(key: &str, value: &str) -> Entry {
    Entry::new(Scope::Person, key, value)
}

fn checkouts(key: &str, value: &str) -> Entry {
    Entry::new(Scope::Checkout, key, value)
}

/// Stands in for git's environment when no variable is set.
#[expect(
    clippy::unnecessary_wraps,
    reason = "it stands in for a read that can fail"
)]
fn unset(_name: &str) -> Result<Option<String>, Unknown> {
    Ok(None)
}

/// Returns a stand-in for git's environment that holds `variables`.
fn set(variables: &[(&str, &str)]) -> impl Fn(&str) -> Result<Option<String>, Unknown> {
    let variables: Vec<(String, String)> = variables
        .iter()
        .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
        .collect();
    move |name| {
        Ok(variables
            .iter()
            .find(|(variable, _)| variable == name)
            .map(|(_, value)| value.clone()))
    }
}

/// Stands in for git's `--get-urlmatch`: the value of the person's last
/// `http.proxy`.
#[expect(
    clippy::unnecessary_wraps,
    reason = "it stands in for a read that can fail"
)]
fn last_plain(proxies: &[&Entry], _origin: &str) -> Result<Option<String>, Unknown> {
    Ok(proxies
        .iter()
        .rfind(|entry| entry.key == "http.proxy")
        .map(|entry| entry.value.clone()))
}

/// Returns a stand-in for the read of the URL that git fetches origin
/// from.
fn origin(url: &str) -> impl FnOnce() -> Option<String> {
    let url = url.to_owned();
    move || Some(url)
}

/// Stands in for a read of origin's URL that failed.
fn no_origin() -> Option<String> {
    None
}

const HTTPS_ORIGIN: &str = "https://example.invalid/acme/app.git";

#[test]
fn the_listing_of_git_config_reads_as_entries_of_the_repository_or_of_the_person() {
    let listing = "local\0http.proxy\nhttp://x\0global\0user.name\nA\nB\0command\0core.bare\0worktree\0remote.origin.proxy\nhttp://y\0system\0http.proxy\n\0";
    assert_eq!(
        entries(listing),
        vec![
            own("http.proxy", "http://x"),
            theirs("user.name", "A\nB"),
            theirs("core.bare", ""),
            checkouts("remote.origin.proxy", "http://y"),
            theirs("http.proxy", ""),
        ]
    );
}

#[test]
fn a_scope_that_git_cannot_name_counts_as_the_repositorys_own() {
    assert_eq!(
        entries("unknown\0http.proxy\nhttp://x\0"),
        vec![checkouts("http.proxy", "http://x")]
    );
}

#[test]
fn a_repository_whose_own_config_names_no_proxy_gives_git_no_option() {
    let proxy = overrides(
        &[
            own("core.sshcommand", "ssh -i key"),
            theirs("http.proxy", "http://plain.invalid"),
        ],
        || panic!("origin's URL is not read"),
        |_, _| panic!("no proxy is matched"),
        |_| panic!("no variable is read"),
    )
    .unwrap();
    assert_eq!(given(&proxy), None);
}

#[test]
fn a_proxy_of_the_repository_gives_way_to_the_proxy_that_the_person_names_for_origin() {
    let cases: [(Vec<Entry>, &str); 4] = [
        (vec![own("http.proxy", "http://127.0.0.1:1")], ""),
        (
            vec![
                theirs("http.proxy", "http://plain.invalid"),
                own("http.proxy", "http://127.0.0.1:1"),
            ],
            "http://plain.invalid",
        ),
        (
            vec![
                theirs("remote.origin.proxy", "http://remote.invalid"),
                theirs("http.proxy", "http://plain.invalid"),
                own("remote.origin.proxy", "http://127.0.0.1:1"),
            ],
            "http://remote.invalid",
        ),
        (
            vec![
                theirs("http.https://example.invalid.proxy", "http://host.invalid"),
                own("http.https://example.invalid.proxy", "http://127.0.0.1:1"),
            ],
            "",
        ),
    ];
    for (config, expected) in cases {
        let proxy = overrides(&config, origin(HTTPS_ORIGIN), last_plain, unset).unwrap();
        assert_eq!(given(&proxy).as_deref(), Some(expected), "{config:?}");
    }
}

#[test]
fn an_origin_that_is_not_an_http_url_gets_no_proxy() {
    let proxy = overrides(
        &[
            theirs("http.proxy", "http://plain.invalid"),
            own("http.proxy", "http://127.0.0.1:1"),
        ],
        origin("ssh://git@example.invalid/acme/app.git"),
        |_, _| panic!("no proxy is matched"),
        set(&[("all_proxy", "http://all.invalid")]),
    )
    .unwrap();
    assert_eq!(given(&proxy).as_deref(), Some(""));
}

#[test]
fn a_config_that_mxv_could_not_read_gives_git_the_proxy_that_the_person_names_for_origin() {
    let person = vec![theirs("http.proxy", "http://plain.invalid")];
    let proxy = overrides(&unread(person), origin(HTTPS_ORIGIN), last_plain, unset).unwrap();
    assert_eq!(given(&proxy).as_deref(), Some("http://plain.invalid"));
    let person = vec![
        theirs("remote.origin.proxy", "http://remote.invalid"),
        theirs("http.proxy", "http://plain.invalid"),
    ];
    let proxy = overrides(
        &unread(person),
        || panic!("origin's URL is not read"),
        |_, _| panic!("no proxy is matched"),
        unset,
    )
    .unwrap();
    assert_eq!(given(&proxy).as_deref(), Some("http://remote.invalid"));
}

#[test]
fn a_url_loses_its_password_and_keeps_its_user_name() {
    for (url, expected) in [
        (
            "https://someone:pl4nt@example.invalid/acme/app.git",
            "https://someone@example.invalid/acme/app.git",
        ),
        (
            "https://someone:pl@nt@example.invalid:8443/app.git?x#y",
            "https://someone@example.invalid:8443/app.git?x#y",
        ),
        (
            "https://someone:@example.invalid",
            "https://someone@example.invalid",
        ),
        (
            "https://someone@example.invalid/a:b@c",
            "https://someone@example.invalid/a:b@c",
        ),
        (
            "https://example.invalid/acme/app.git",
            "https://example.invalid/acme/app.git",
        ),
    ] {
        assert_eq!(without_password(url), expected, "{url}");
    }
}

#[test]
fn git_matches_the_persons_proxy_to_origin_by_its_host_pattern_user_name_and_path() {
    let fixture = fixture();
    // The clone's own proxy must not be read by the match.
    git(
        &fixture.clone,
        &["config", "http.proxy", "http://own.invalid"],
    );
    let proxies = [
        theirs("http.proxy", "http://plain.invalid"),
        theirs(
            "http.https://*.example.invalid.proxy",
            "http://star.invalid",
        ),
        theirs(
            "http.https://someone@app.example.invalid.proxy",
            "http://user.invalid",
        ),
        theirs(
            "http.https://other.example.invalid/acme.proxy",
            "http://path.invalid",
        ),
    ];
    let proxies: Vec<&Entry> = proxies.iter().collect();
    for (origin, expected) in [
        (
            "https://app.example.invalid/acme/app.git",
            "http://star.invalid",
        ),
        (
            "https://someone@app.example.invalid/acme/app.git",
            "http://user.invalid",
        ),
        (
            "https://other.example.invalid/acme/app.git",
            "http://path.invalid",
        ),
        (
            "https://example.invalid/acme/app.git",
            "http://plain.invalid",
        ),
    ] {
        assert_eq!(
            url_match(&fixture.clone, &proxies, origin),
            Ok(Some(expected.to_owned())),
            "{origin}"
        );
    }
    let none = [theirs(
        "http.https://other.invalid.proxy",
        "http://other.invalid",
    )];
    let none: Vec<&Entry> = none.iter().collect();
    assert_eq!(
        url_match(
            &fixture.clone,
            &none,
            "https://example.invalid/acme/app.git"
        ),
        Ok(None)
    );
}

#[test]
fn no_proxy_names_a_host_as_curl_reads_it() {
    for (host, list, sent_past) in [
        ("example.invalid", "example.invalid", true),
        ("Git.Example.Invalid", "example.invalid", true),
        ("git.example.invalid", ".example.invalid", true),
        ("git.example.invalid.", "example.invalid.", true),
        ("example.invalid", "other.invalid, example.invalid", true),
        ("example.invalid", "other.invalid , example.invalid", true),
        ("example.invalid", ",,example.invalid,", true),
        ("example.invalid", "  example.invalid  ", true),
        // curl reads names after the first only when a comma separates them.
        ("example.invalid", "other.invalid example.invalid", false),
        ("example.invalid", "other.invalid\texample.invalid", false),
        ("example.invalid", "example.invalid other.invalid", true),
        ("example.invalid", "example.invalid\nother.invalid", false),
        ("anything.invalid", "*", true),
        ("badexample.invalid", "example.invalid", false),
        ("example.invalid", "git.example.invalid", false),
        ("example.invalid", "", false),
        ("example.invalid", "*.example.invalid", false),
        ("127.0.0.1", "127.0.0.1", true),
        ("127.0.0.1", "127.0.0.0/8", true),
        ("128.0.0.1", "127.0.0.0/8", false),
        ("127.0.0.1", "127.0.0.2", false),
        ("[::1]", "::1", true),
        // curl matches no address written in brackets.
        ("[::1]", "[::1]", false),
        ("[2001:db8::1]", "[2001:db8::1]", false),
        ("[2001:db8::1]", "2001:db8::1", true),
        ("[fd00::5]", "fd00::/8", true),
        ("[fe00::5]", "fd00::/8", false),
        ("127.0.0.1", "127.0.0.1/33", false),
    ] {
        assert_eq!(excluded(host, list), sent_past, "{host} in {list:?}");
    }
}

#[test]
fn git_matches_the_persons_proxy_to_origin_without_the_password_of_origin_on_its_command_line() {
    let fixture = fixture();
    let trace = fixture.dir.path().join("trace");
    let proxies = [
        theirs("http.proxy", "http://plain.invalid"),
        theirs(
            "http.https://someone@app.example.invalid.proxy",
            "http://user.invalid",
        ),
    ];
    let proxies: Vec<&Entry> = proxies.iter().collect();
    let matched = with_env(&[("GIT_TRACE", &trace.display().to_string())], || {
        url_match(
            &fixture.clone,
            &proxies,
            "https://someone:pl4nt@app.example.invalid/acme/app.git",
        )
    });
    assert_eq!(matched, Ok(Some("http://user.invalid".to_owned())));
    #[expect(
        clippy::disallowed_methods,
        reason = "the test reads the trace that git wrote"
    )]
    let traced = std::fs::read_to_string(&trace).unwrap();
    assert!(traced.contains("--get-urlmatch"), "{traced}");
    assert!(!traced.contains("pl4nt"), "{traced}");
}

#[test]
fn a_config_that_mxv_could_not_read_with_no_origin_gives_git_the_persons_plain_proxy() {
    let person = vec![theirs("http.proxy", "http://plain.invalid")];
    let proxy = overrides(
        &unread(person),
        no_origin,
        |_, _| panic!("no proxy is matched"),
        set(&[("all_proxy", "http://all.invalid")]),
    )
    .unwrap();
    assert_eq!(given(&proxy).as_deref(), Some("http://plain.invalid"));
}

/// Variables of git's environment, each a name and a value.
type Variables<'a> = &'a [(&'a str, &'a str)];

#[test]
fn a_proxy_of_the_repository_gives_way_to_the_proxy_of_the_environment_when_the_person_names_none()
{
    let https = "https://example.invalid/acme/app.git";
    let http = "http://example.invalid/acme/app.git";
    let cases: [(&str, Variables, &str); 10] = [
        (
            https,
            &[("https_proxy", "http://s.invalid")],
            "http://s.invalid",
        ),
        (
            https,
            &[("HTTPS_PROXY", "http://S.invalid")],
            "http://S.invalid",
        ),
        (
            https,
            &[
                ("HTTPS_PROXY", "http://S.invalid"),
                ("https_proxy", "http://s.invalid"),
            ],
            "http://s.invalid",
        ),
        (https, &[("http_proxy", "http://h.invalid")], ""),
        (
            http,
            &[("http_proxy", "http://h.invalid")],
            "http://h.invalid",
        ),
        // git, like curl, reads no HTTP_PROXY.
        (http, &[("HTTP_PROXY", "http://H.invalid")], ""),
        (
            http,
            &[
                ("ALL_PROXY", "http://A.invalid"),
                ("all_proxy", "http://a.invalid"),
            ],
            "http://a.invalid",
        ),
        (
            https,
            &[("ALL_PROXY", "http://A.invalid")],
            "http://A.invalid",
        ),
        // A variable set to an empty value turns proxying off.
        (
            https,
            &[("https_proxy", ""), ("all_proxy", "http://a.invalid")],
            "",
        ),
        (https, &[], ""),
    ];
    for (url, variables, expected) in cases {
        let config = [
            own("http.proxy", "http://127.0.0.1:1"),
            theirs("http.https://other.invalid.proxy", "http://other.invalid"),
        ];
        let proxy = overrides(&config, origin(url), |_, _| Ok(None), set(variables)).unwrap();
        assert_eq!(
            given(&proxy).as_deref(),
            Some(expected),
            "{url} {variables:?}"
        );
    }
}

#[test]
fn a_config_that_mxv_could_not_read_with_no_origin_gives_git_the_proxy_that_both_schemes_share() {
    for (variables, expected) in [
        (&[][..], Ok(Some(String::new()))),
        (
            &[("all_proxy", "http://a.invalid")][..],
            Ok(Some("http://a.invalid".to_owned())),
        ),
        (
            &[
                ("https_proxy", "http://a.invalid"),
                ("http_proxy", "http://a.invalid"),
            ][..],
            Ok(Some("http://a.invalid".to_owned())),
        ),
        (&[("https_proxy", "http://s.invalid")][..], Err(Unknown)),
    ] {
        let proxy = overrides(
            &unread(Vec::new()),
            no_origin,
            |_, _| panic!("no proxy is matched"),
            set(variables),
        );
        assert_eq!(proxy.map(|proxy| given(&proxy)), expected, "{variables:?}");
    }
}

#[test]
fn a_config_that_mxv_could_not_read_with_no_origin_and_a_proxy_for_a_url_cannot_tell_the_proxy() {
    let person = vec![
        theirs("http.proxy", "http://plain.invalid"),
        theirs("http.https://example.invalid.proxy", "http://host.invalid"),
    ];
    let proxy = overrides(
        &unread(person),
        no_origin,
        |_, _| panic!("no proxy is matched"),
        unset,
    );
    assert_eq!(proxy, Err(Unknown));
}

#[test]
fn the_scheme_and_the_matched_url_are_those_of_the_url_that_git_fetches_origin_from() {
    let config = [
        own("http.proxy", "http://127.0.0.1:2"),
        theirs("http.https://example.invalid.proxy", "http://host.invalid"),
    ];
    let proxy = overrides(
        &config,
        origin(HTTPS_ORIGIN),
        |_, url| {
            assert_eq!(url, HTTPS_ORIGIN);
            Ok(None)
        },
        set(&[
            ("https_proxy", "http://s.invalid"),
            ("http_proxy", "http://h.invalid"),
        ]),
    )
    .unwrap();
    assert_eq!(given(&proxy).as_deref(), Some("http://s.invalid"));
}

#[test]
fn a_variable_that_mxv_could_not_read_leaves_the_proxy_unknown() {
    let fails = |name: &str| {
        if name == "https_proxy" {
            Err(Unknown)
        } else {
            Ok(None)
        }
    };
    let config = [own("http.proxy", "http://127.0.0.1:2")];
    assert_eq!(
        overrides(&config, origin(HTTPS_ORIGIN), last_plain, fails),
        Err(Unknown)
    );
    assert_eq!(
        overrides(&unread(Vec::new()), no_origin, last_plain, fails),
        Err(Unknown)
    );
    // A variable that git reads before the one that failed decides the
    // proxy, so the failed read does not matter.
    let first = |name: &str| match name {
        "http_proxy" => Ok(Some("http://h.invalid".to_owned())),
        _ => Err(Unknown),
    };
    let proxy = overrides(
        &config,
        origin("http://example.invalid/acme/app.git"),
        last_plain,
        first,
    )
    .unwrap();
    assert_eq!(given(&proxy).as_deref(), Some("http://h.invalid"));
}

#[test]
fn a_match_that_mxv_could_not_finish_leaves_the_proxy_unknown() {
    let config = [
        own("http.proxy", "http://127.0.0.1:2"),
        theirs("http.https://example.invalid.proxy", "http://host.invalid"),
    ];
    assert_eq!(
        overrides(
            &config,
            origin(HTTPS_ORIGIN),
            |_, _| Err(Unknown),
            set(&[("https_proxy", "http://s.invalid")])
        ),
        Err(Unknown)
    );
}

#[test]
fn the_local_config_of_a_worktree_checkout_is_the_persons() {
    let worktree = |config: Vec<Entry>| {
        overrides(
            &of_a_worktree(config),
            origin(HTTPS_ORIGIN),
            last_plain,
            unset,
        )
        .map(|proxy| given(&proxy))
    };
    assert_eq!(
        worktree(vec![own("http.proxy", "http://127.0.0.1:1")]),
        Ok(None)
    );
    assert_eq!(
        worktree(vec![
            own("http.proxy", "http://local.invalid"),
            checkouts("http.proxy", "http://127.0.0.1:2"),
        ]),
        Ok(Some("http://local.invalid".to_owned()))
    );
}
