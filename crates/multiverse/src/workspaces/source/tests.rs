use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;

use super::RepoSource;
use crate::repo_url::RepoUrlError;

#[test]
fn a_url_with_a_password_and_no_path_port_or_closed_bracket_is_refused_and_never_read_as_a_path() {
    for text in [
        "https://u:ab'cd@example.invalid",
        "https://u:ab cd@example.invalid:x/a",
        "ssh://git:ab'cd@example.invalid",
        "https://u:s3cret@[::1/a",
    ] {
        assert_eq!(
            RepoSource::from_argument(text),
            Err(RepoUrlError::UserInfo),
            "{text}"
        );
    }
}

#[test]
fn a_value_with_a_scheme_that_names_no_repository_is_refused_and_a_plain_missing_path_stays_a_path()
{
    for (text, refusal) in [
        ("https://example.invalid", RepoUrlError::Malformed),
        ("https://example.invalid:x/a", RepoUrlError::Port),
    ] {
        assert_eq!(RepoSource::from_argument(text), Err(refusal), "{text}");
    }
    assert_eq!(
        RepoSource::from_argument("no-such-directory"),
        Ok(RepoSource::Path(PathBuf::from("no-such-directory")))
    );
}

#[test]
fn a_value_that_is_not_utf8_is_refused_when_it_holds_a_password_and_is_a_path_otherwise() {
    for bytes in [
        &b"https://u:s3cret@example.invalid/acme/\xff"[..],
        &b"https://u:s3cret@\xff"[..],
        &b"someone:s3cret@example.invalid:acme/\xff"[..],
    ] {
        let path = PathBuf::from(OsStr::from_bytes(bytes));
        assert_eq!(
            RepoSource::from_argument(path),
            Err(RepoUrlError::UserInfo),
            "{bytes:?}"
        );
    }
    for bytes in [
        &b"no-such-\xff-directory"[..],
        &b"no-such-\xff:directory"[..],
    ] {
        let path = PathBuf::from(OsStr::from_bytes(bytes));
        assert_eq!(
            RepoSource::from_argument(path.clone()),
            Ok(RepoSource::Path(path)),
            "{bytes:?}"
        );
    }
}
