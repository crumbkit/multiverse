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
        "https://github.com:port/acme/app",
    ] {
        assert_eq!(RepoUrl::parse(text), Err(RepoUrlError::Malformed), "{text}");
    }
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
