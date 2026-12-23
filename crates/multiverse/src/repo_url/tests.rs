use super::{GitRemote, RepoUrl, RepoUrlError};

/// The password planted in each URL that a test refuses or cleans, which
/// no output may hold.
const PLANTED: &str = "s3cret";

fn parsed(text: &str) -> RepoUrl {
    RepoUrl::parse(text).unwrap_or_else(|error| panic!("{text}: {error}"))
}

#[test]
fn an_accepted_url_prints_as_it_was_given() {
    for text in [
        "https://github.com/acme/app",
        "https://github.com/acme/app.git",
        "HTTPS://GitHub.com/acme/App",
        "http://github.com:80/acme/app",
        "git://github.com:9418/acme/app",
        "ssh://git@github.com/acme/app.git/",
        "ssh://deploy@git.example.com:2222/team/app.git",
        "git+ssh://git@github.com/acme/app",
        "ssh+git://github.com/acme/app",
        "git@github.com:acme/app.git",
        "github.com:acme/app",
        "file:///srv/repos/app",
        "/srv/repos/app",
        "../origin.git",
        "https://[::1]:8443/acme/app",
    ] {
        assert_eq!(parsed(text).to_string(), text);
    }
}

#[test]
fn a_user_name_or_a_password_in_an_http_https_or_git_url_is_refused() {
    for text in [
        "https://someone:s3cret@github.com/acme/app",
        "https://token@github.com/acme/app",
        "http://someone:s3cret@github.com/acme/app",
        "git://someone@github.com/acme/app",
    ] {
        assert_eq!(RepoUrl::parse(text), Err(RepoUrlError::UserInfo), "{text}");
    }
}

#[test]
fn an_ssh_url_keeps_its_user_name_and_refuses_a_password() {
    assert_eq!(
        parsed("ssh://git@github.com/acme/app").to_string(),
        "ssh://git@github.com/acme/app"
    );
    for text in [
        "ssh://git:s3cret@github.com/acme/app",
        "git+ssh://git:s3cret@github.com/acme/app",
        "someone:s3cret@github.com:acme/ledger",
    ] {
        assert_eq!(RepoUrl::parse(text), Err(RepoUrlError::UserInfo), "{text}");
    }
}

#[test]
fn a_url_whose_path_holds_another_urls_credential_is_refused() {
    assert_eq!(
        RepoUrl::parse("ssh://github.com/acme/ledger/https://u:s3cret@x.example/y"),
        Err(RepoUrlError::UserInfo)
    );
    assert_eq!(
        RepoUrl::parse("https://bob:ab/s3cret@github.com/acme/harness.git"),
        Err(RepoUrlError::UserInfo)
    );
}

#[test]
fn a_query_or_a_fragment_is_refused_and_the_same_url_without_it_is_accepted() {
    for text in [
        "https://github.com/acme/app.git?access_token=s3cret",
        "https://github.com/acme/app.git#s3cret",
        "ssh://git@github.com/acme/app.git?s3cret",
        "git@github.com:acme/app.git?s3cret",
        "file:///srv/repos/app?s3cret",
    ] {
        assert_eq!(RepoUrl::parse(text), Err(RepoUrlError::Query), "{text}");
    }
    parsed("https://github.com/acme/app.git");
}

#[test]
fn a_scheme_other_than_ssh_git_http_https_and_file_is_refused() {
    for text in [
        "op://acme-vault/acme-item/field",
        "ftp://files.acme.example/acme/app.git",
        "ext::sh -c touch% /tmp/pwned",
        "fd::7",
    ] {
        assert_eq!(RepoUrl::parse(text), Err(RepoUrlError::Scheme), "{text}");
    }
}

#[test]
fn a_text_or_a_host_that_starts_with_a_dash_is_refused() {
    for text in [
        "-x:y",
        "--upload-pack=touch:x",
        "ssh://-oProxyCommand=touch/acme/app",
        "-oProxyCommand=touch@github.com:acme/app",
    ] {
        assert_eq!(RepoUrl::parse(text), Err(RepoUrlError::Option), "{text}");
    }
}

#[test]
fn a_url_without_a_host_or_a_path_names_no_repository() {
    for text in [
        "",
        "https://github.com",
        "https://github.com/",
        "https:///acme/app",
    ] {
        assert_eq!(RepoUrl::parse(text), Err(RepoUrlError::Malformed), "{text}");
    }
    assert_eq!(
        RepoUrl::parse("https://github.com:port/acme/app"),
        Err(RepoUrlError::Port)
    );
}

#[test]
fn a_refusal_holds_no_part_of_the_text() {
    for text in [
        "https://someone:s3cret@github.com/acme/app",
        "https://github.com/acme/app?s3cret",
        "s3cret://github.com/acme/app",
        "-s3cret:x",
        "https://s3cret",
    ] {
        let error = RepoUrl::parse(text).unwrap_err();
        assert!(!error.to_string().contains(PLANTED), "{error}");
        assert!(!format!("{error:?}").contains(PLANTED), "{error:?}");
    }
}

#[test]
fn a_repository_origin_loses_its_password_and_keeps_it_only_for_git() {
    for (text, shown) in [
        (
            "https://someone:s3cret@github.com/acme/app",
            "https://github.com/acme/app",
        ),
        (
            "https://s3cret@github.com/acme/app",
            "https://github.com/acme/app",
        ),
        (
            "ssh://git:s3cret@github.com/acme/app",
            "ssh://git@github.com/acme/app",
        ),
        ("git@github.com:acme/app.git", "git@github.com:acme/app.git"),
        ("../origin.git", "../origin.git"),
    ] {
        let remote = RepoUrl::from_remote(text).unwrap();
        assert_eq!(remote.url().to_string(), shown, "{text}");
        assert_eq!(remote.for_git(), text);
        assert_eq!(format!("{remote:?}"), "GitRemote(..)");
    }
}

#[test]
fn a_repository_origin_says_whether_it_dropped_a_password() {
    for (text, dropped) in [
        ("https://someone:s3cret@github.com/acme/app", true),
        ("https://s3cret@github.com/acme/app", true),
        ("ssh://git:s3cret@github.com/acme/app", true),
        ("ssh://git@github.com/acme/app", false),
        ("https://github.com/acme/app", false),
        ("git@github.com:acme/app.git", false),
        ("../origin.git", false),
    ] {
        let remote = RepoUrl::from_remote(text).unwrap();
        assert_eq!(remote.dropped_password(), dropped, "{text}");
    }
}

#[test]
fn a_repository_origin_with_a_query_a_foreign_scheme_or_a_dash_is_refused() {
    for (text, error) in [
        (
            "https://github.com/acme/app?token=s3cret",
            RepoUrlError::Query,
        ),
        ("op://acme-vault/item/field", RepoUrlError::Scheme),
        ("-x:y", RepoUrlError::Option),
        (
            "ssh://github.com/acme/ledger/https://u:s3cret@x.example/y",
            RepoUrlError::UserInfo,
        ),
    ] {
        assert_eq!(RepoUrl::from_remote(text).unwrap_err(), error, "{text}");
    }
}

#[test]
fn a_remote_made_from_a_url_passes_git_the_url_as_it_prints() {
    let url = parsed("ssh://git@github.com/acme/app");
    let remote = GitRemote::from(url.clone());
    assert_eq!(remote.for_git(), "ssh://git@github.com/acme/app");
    assert_eq!(remote.url(), &url);
}

/// The user information, hosts, ports and paths that the generated URLs
/// below combine.
const USERS: [&str; 5] = ["", "git@", "token@", "someone:s3cret@", ":s3cret@"];
const HOSTS: [&str; 4] = ["github.com", "GIT.example.com", "[::1]", "h"];
const PORTS: [&str; 3] = ["", ":22", ":8443"];
const PATHS: [&str; 6] = [
    "/acme/app",
    "/acme/app.git/",
    "/s3cret/app",
    "/a/b?s3cret",
    "/a#s3cret",
    "/a/https://u:s3cret@x.example/y",
];
const SCHEMES: [&str; 8] = [
    "https", "http", "git", "ssh", "git+ssh", "ssh+git", "HTTPS", "file",
];

#[test]
fn no_url_prints_a_planted_password_from_its_user_information_query_or_fragment() {
    let mut texts = Vec::new();
    for scheme in SCHEMES {
        for user in USERS {
            for host in HOSTS {
                for port in PORTS {
                    for path in PATHS {
                        texts.push(format!("{scheme}://{user}{host}{port}{path}"));
                    }
                }
            }
        }
    }
    for user in USERS {
        for host in HOSTS {
            for path in PATHS {
                let path = path.trim_start_matches('/');
                texts.push(format!("{user}{host}:{path}"));
            }
        }
    }
    for text in &texts {
        // A path component named after the planted text is no credential,
        // so only the parts that can hold one are checked.
        let checked = !text.contains("s3cret/app");
        for read in [
            RepoUrl::parse(text),
            RepoUrl::from_remote(text).map(|remote| remote.url().clone()),
        ] {
            let Ok(url) = read else { continue };
            if checked {
                assert!(!url.to_string().contains(PLANTED), "{text} -> {url}");
                assert!(!format!("{url:?}").contains(PLANTED), "{text} -> {url:?}");
            }
        }
    }
}

#[test]
fn user_information_is_refused_before_a_url_is_found_to_name_no_host_or_path() {
    for text in [
        "https://u:ab'cd@example.invalid",
        "https://u:ab cd@example.invalid:x/a",
        "ssh://git:ab'cd@example.invalid",
        "https://u:s3cret@[::1/a",
        "https://token@example.invalid",
        "git://u@example.invalid:port/a",
        ":s3cret@example.invalid/a",
    ] {
        assert_eq!(RepoUrl::parse(text), Err(RepoUrlError::UserInfo), "{text}");
    }
    // The twins: the same URLs without the user information still name no
    // host and path of a repository.
    for text in [
        "https://example.invalid",
        "ssh://example.invalid",
        "https://[::1/a",
        ":example.invalid/a",
    ] {
        assert_eq!(RepoUrl::parse(text), Err(RepoUrlError::Malformed), "{text}");
    }
    assert_eq!(
        RepoUrl::parse("https://example.invalid:x/a"),
        Err(RepoUrlError::Port)
    );
}

#[test]
fn a_percent_sign_in_an_ssh_user_name_is_refused_and_a_plain_user_name_is_kept() {
    for text in [
        "ssh://git%3As3cret@example.invalid/acme/app",
        "git%3As3cret@example.invalid:acme/app",
    ] {
        assert_eq!(RepoUrl::parse(text), Err(RepoUrlError::UserInfo), "{text}");
        let remote = RepoUrl::from_remote(text).unwrap();
        assert!(!remote.url().to_string().contains(PLANTED), "{text}");
        assert_eq!(remote.for_git(), text);
    }
    assert_eq!(
        parsed("ssh://git@example.invalid/acme/app").to_string(),
        "ssh://git@example.invalid/acme/app"
    );
}

#[test]
fn a_bracketed_host_that_starts_with_a_dash_is_refused_and_a_bracketed_address_is_accepted() {
    for text in [
        "ssh://[-oProxyCommand=x]/a/b",
        "ssh://git@[-oProxyCommand=x]:22/a/b",
        "[-oProxyCommand=x]:a/b",
    ] {
        assert_eq!(RepoUrl::parse(text), Err(RepoUrlError::Option), "{text}");
        assert_eq!(
            RepoUrl::from_remote(text).unwrap_err(),
            RepoUrlError::Option,
            "{text}"
        );
    }
    assert_eq!(parsed("ssh://[::1]/a/b").to_string(), "ssh://[::1]/a/b");
}

/// A small deterministic generator, so the property test below reads the
/// same texts on every run and needs no dependency.
struct Texts(u64);

impl Texts {
    fn pick<'a>(&mut self, choices: &[&'a str]) -> &'a str {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        let index = usize::try_from(self.0 % choices.len() as u64).unwrap();
        choices[index]
    }
}

/// The parts that the generated texts join. The planted password appears
/// only in parts that can hold a credential: user information, a query
/// and a fragment.
const GEN_SCHEMES: [&str; 9] = [
    "https://",
    "http://",
    "git://",
    "ssh://",
    "git+ssh://",
    "HTTPS://",
    "file://",
    "op://",
    "",
];
const GEN_USERS: [&str; 9] = [
    "",
    "",
    "git@",
    "token@",
    "u:s3cret@",
    "u:ab's3cret@",
    "u:ab s3cret@",
    "git%3As3cret@",
    ":s3cret@",
];
const GEN_HOSTS: [&str; 6] = [
    "example.invalid",
    "EXAMPLE.invalid",
    "[::1]",
    "[::1",
    "-x",
    "h",
];
const GEN_PORTS: [&str; 4] = ["", ":22", ":x", ":"];
const GEN_PATHS: [&str; 7] = [
    "/acme/app",
    "/acme/app.git/",
    "",
    "/",
    ":acme/app",
    "/a b/c",
    "/./",
];
const GEN_TAILS: [&str; 4] = ["", "", "?s3cret", "#s3cret"];
const GEN_LOCALS: [&str; 6] = [
    "/srv/repos/app",
    "../origin.git",
    "./app",
    "relative/dir",
    "/srv/repo with space",
    "app",
];

#[test]
fn every_generated_url_is_refused_or_prints_no_planted_password_and_reads_back_the_same() {
    let mut texts = Texts(0x9e37_79b9_7f4a_7c15);
    for _ in 0..20_000 {
        let text = [
            texts.pick(&GEN_SCHEMES),
            texts.pick(&GEN_USERS),
            texts.pick(&GEN_HOSTS),
            texts.pick(&GEN_PORTS),
            texts.pick(&GEN_PATHS),
            texts.pick(&GEN_TAILS),
        ]
        .concat();
        // A text with no scheme and no `:` is a path on this machine, which
        // git reads as a path and mxv prints as given.
        let path = !text.contains(':');
        let planted_in_user_info = !path && text.contains("s3cret@");
        let parsed = RepoUrl::parse(&text);
        if planted_in_user_info {
            assert!(
                matches!(
                    parsed,
                    Err(RepoUrlError::UserInfo
                        | RepoUrlError::Query
                        | RepoUrlError::Scheme
                        | RepoUrlError::Option)
                ),
                "{text}: {parsed:?}"
            );
        }
        for read in [
            parsed.clone(),
            RepoUrl::from_remote(&text).map(|remote| remote.url().clone()),
        ] {
            let Ok(url) = read else { continue };
            if path {
                assert!(matches!(url, RepoUrl::Local { scheme: None, .. }), "{text}");
                continue;
            }
            assert!(!url.to_string().contains(PLANTED), "{text} -> {url}");
            assert!(!format!("{url:?}").contains(PLANTED), "{text} -> {url:?}");
        }
        if let Ok(url) = parsed {
            assert_eq!(RepoUrl::parse(&url.to_string()), Ok(url), "{text}");
        }
    }
    for local in GEN_LOCALS {
        let url = parsed(local);
        assert!(
            matches!(url, RepoUrl::Local { scheme: None, .. }),
            "{local}"
        );
        assert_eq!(url.to_string(), local);
    }
}

#[test]
fn a_percent_encoded_dash_at_the_start_of_a_host_is_refused_and_an_encoded_letter_elsewhere_is_not()
{
    for text in [
        "ssh://%2DoProxyCommand=x/a",
        "ssh://%2doProxyCommand=x/a",
        "ssh://git@%2DoProxyCommand=x/a",
        "ssh://[%2DoProxyCommand=x]/a",
        "%2DoProxyCommand=x:a/b",
        "git@%2DoProxyCommand=x:a/b",
    ] {
        assert_eq!(RepoUrl::parse(text), Err(RepoUrlError::Option), "{text}");
        assert_eq!(
            RepoUrl::from_remote(text).unwrap_err(),
            RepoUrlError::Option,
            "{text}"
        );
    }
    parsed("ssh://git@example.invalid/acme/app");
    parsed("ssh://git@example.invalid/acme/a%2Db");
}

#[test]
fn a_percent_encoded_at_sign_in_an_ssh_path_is_refused_and_the_same_path_without_it_is_accepted() {
    for text in [
        "ssh://git@example.invalid/acme/ledger/https://u%3As3cret%40x.example/y",
        "ssh://git@example.invalid/a%40s3cret",
        "ssh://git@example.invalid/a%40S3cret%2540",
        "git@example.invalid:acme/a%40s3cret",
    ] {
        let refused = RepoUrl::parse(text);
        assert_eq!(refused, Err(RepoUrlError::UserInfo), "{text}");
        assert!(!format!("{refused:?}").contains(PLANTED), "{text}");
        assert_eq!(
            RepoUrl::from_remote(text).unwrap_err(),
            RepoUrlError::UserInfo,
            "{text}"
        );
    }
    assert_eq!(
        parsed("ssh://git@example.invalid/acme/ledger").to_string(),
        "ssh://git@example.invalid/acme/ledger"
    );
    parsed("ssh://git@example.invalid/acme/a%20b");
}

#[test]
fn an_encoded_ssh_user_name_is_kept_as_written_unless_it_hides_a_password() {
    let url = "ssh://first.last%40corp.invalid@example.invalid/acme/app";
    assert_eq!(parsed(url).to_string(), url);
    for (text, shown) in [
        (url, url),
        (
            "ssh://first.last%40corp.invalid:s3cret@example.invalid/acme/app",
            url,
        ),
        (
            "ssh://git%253As3cret@example.invalid/acme/app",
            "ssh://example.invalid/acme/app",
        ),
    ] {
        let remote = RepoUrl::from_remote(text).unwrap();
        assert_eq!(remote.url().to_string(), shown, "{text}");
    }
}

/// Asserts that `text` is refused with `error`, wherever mxv reads it.
fn refused_everywhere(text: &str, error: RepoUrlError) {
    assert_eq!(RepoUrl::parse(text), Err(error), "{text}");
    assert_eq!(RepoUrl::from_remote(text).unwrap_err(), error, "{text}");
}

#[test]
fn user_information_that_git_would_read_as_a_host_is_refused() {
    for text in [
        "ssh://other.invalid%2Fx@example.invalid/acme/app",
        "ssh://%5Bother.invalid%5D@example.invalid/acme/app",
        "ssh://git%40%5Bother.invalid%5D@example.invalid/acme/app",
        "ssh://git@[other.invalid]@example.invalid/acme/app",
        "git@[other.invalid]@example.invalid:acme/app",
        "ssh://git:s3%2Fcret@example.invalid/acme/app",
        "git://u:s3%2Fcret@example.invalid/acme/app",
        "ssh://git:s3cret@example.invalid:2222/acme/app",
        "git://example.invalid/acme/a%40%5Bother.invalid%5D/b",
    ] {
        refused_everywhere(text, RepoUrlError::UserInfo);
    }
}

#[test]
fn a_host_is_letters_digits_and_four_marks_or_an_ipv6_address_in_brackets() {
    for host in [
        "other.invalid%2Fx.example.invalid",
        "ex%61mple.invalid",
        "a b",
        "a;b",
        "[ab:22]",
        "[example.invalid]",
        "[::1%25en0]",
        "ex\u{e4}mple.invalid",
    ] {
        refused_everywhere(&format!("ssh://git@{host}/acme/app"), RepoUrlError::Host);
        refused_everywhere(&format!("https://{host}/acme/app"), RepoUrlError::Host);
    }
    refused_everywhere("git@b\u{fc}cher.example:acme/app", RepoUrlError::Host);
    for text in [
        "https://example.invalid:65536/acme/app",
        "ssh://git@example.invalid:99999/acme/app",
        "https://[::1]:65536/acme/app",
        "git://example.invalid:/acme/app",
    ] {
        refused_everywhere(text, RepoUrlError::Port);
    }
    for host in [
        "build_host-1.example.invalid",
        "a+b",
        "[::1]:65535",
        "[::ffff:127.0.0.1]",
    ] {
        parsed(&format!("ssh://git@{host}/acme/app"));
        parsed(&format!("https://{host}/acme/app"));
    }
}

#[test]
fn a_refused_host_is_named_as_the_fault_and_its_characters_are_not_printed() {
    let text = RepoUrlError::Host.to_string();
    assert_eq!(
        text,
        "whose host mxv does not take: a host name must use ASCII letters, digits or `._+-`, and an IPv6 address must be in brackets and have no zone"
    );
    assert!(!text.contains("names no host"), "{text}");
}

#[test]
fn a_port_over_65535_is_named_as_the_fault() {
    let text = RepoUrlError::Port.to_string();
    assert_eq!(text, "whose port is not a number from 0 to 65535");
    assert!(!text.contains("names no host"), "{text}");
}

/// git looks up all that comes before a `git://` URL's host, such as
/// `someone:s3cret@example.invalid`, as one host name, so the host that
/// mxv would show is not the one that git contacts.
#[test]
fn user_information_in_a_git_url_is_refused_even_in_a_repository_origin() {
    for text in [
        "git://someone:s3cret@example.invalid/acme/app",
        "git://someone@example.invalid/acme/app",
        "GIT://someone:s3cret@example.invalid:9418/acme/app",
        "git://someone%3As3cret@example.invalid/acme/app",
        "git://:s3cret@[::1]/acme/app",
    ] {
        refused_everywhere(text, RepoUrlError::UserInfo);
    }
    for text in [
        "ssh://git:s3cret@example.invalid/acme/app",
        "https://someone:s3cret@example.invalid/acme/app",
    ] {
        assert!(RepoUrl::from_remote(text).is_ok(), "{text}");
    }
}

#[test]
fn an_encoded_user_name_with_another_character_is_refused_and_left_out_of_an_origin() {
    for name in ["a%3Bb", "a%20b", "CORP%5Cjane", "jos%C3%A9", "a%00b", "a%"] {
        let text = format!("ssh://{name}@example.invalid/acme/app");
        assert_eq!(RepoUrl::parse(&text), Err(RepoUrlError::UserInfo), "{text}");
        let remote = RepoUrl::from_remote(&text).unwrap();
        assert_eq!(remote.url().to_string(), "ssh://example.invalid/acme/app");
        assert!(remote.dropped_password());
    }
}

/// A password with an `@`, a `:`, a `%` and a space, whose parts stand in no
/// other text of these tests.
const PASSWORD: &str = "pl4nt@m1d:n3xt%zz t41l";

/// The parts of [`PASSWORD`], none of which a refusal may hold.
const PARTS: [&str; 4] = ["pl4nt", "m1d", "n3xt", "t41l"];

/// Returns origins written without their scheme, or with its `:` left out,
/// whose sign-in details hold [`PASSWORD`], with a user name and without
/// one.
fn origins_without_a_scheme() -> [String; 4] {
    [
        format!("//someone:{PASSWORD}@example.invalid/acme/app"),
        format!("https//someone:{PASSWORD}@example.invalid/acme/app"),
        format!("//:{PASSWORD}@example.invalid/acme/app"),
        format!("https//:{PASSWORD}@example.invalid/acme/app"),
    ]
}

#[test]
fn a_path_whose_component_reads_as_a_user_a_password_and_a_host_is_refused_everywhere() {
    for text in origins_without_a_scheme() {
        refused_everywhere(&text, RepoUrlError::UserInfo);
        let refusal = RepoUrl::from_remote(&text).unwrap_err();
        let printed = format!("{refusal} {refusal:?}");
        for part in PARTS {
            assert!(!printed.contains(part), "{text}: {printed}");
        }
    }
}

#[test]
fn a_path_whose_component_has_a_password_and_a_host_without_a_user_name_is_refused() {
    refused_everywhere("/srv/:b@c/app", RepoUrlError::UserInfo);
}

#[test]
fn a_path_with_an_at_sign_or_a_colon_that_reads_as_no_sign_in_stays_a_path() {
    for text in [
        "/srv/a@b/app",
        "/srv/someone@example.invalid/app",
        "../origin.git",
        "repos/app",
        "/srv/a@b:c/app",
        "/mnt/c:/repos/app",
        "./c:/repos/app",
        "/srv/a:b/app",
        "/srv/a:b@/app",
    ] {
        assert_eq!(
            parsed(text),
            RepoUrl::Local {
                scheme: None,
                path: text.into(),
            },
            "{text}"
        );
        assert_eq!(RepoUrl::from_remote(text).unwrap().for_git(), text);
    }
}

#[test]
fn the_scp_like_form_and_a_windows_like_name_keep_reading_as_before() {
    for text in [
        "git@github.com:acme/app.git",
        r"C:\repos\app",
        "C:/repos/app",
    ] {
        assert!(
            matches!(parsed(text), RepoUrl::Remote { scheme: None, .. }),
            "{text}"
        );
    }
}
