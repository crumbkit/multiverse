use super::ArchivedOrigin;
use crate::repo_url::{RepoUrl, RepoUrlError};

fn read(text: &str) -> ArchivedOrigin {
    serde_json::from_value(serde_json::Value::String(text.to_owned())).unwrap()
}

#[test]
fn an_archived_origin_reads_and_writes_back_the_same_text() {
    for text in [
        "ssh://git@github.com/acme/app.git",
        "https://github.com/acme/app",
        "git@github.com:acme/app.git",
        "/srv/repos/app.git",
        "../origin.git",
    ] {
        let origin = read(text);
        assert_eq!(origin.url().unwrap().to_string(), text);
        assert_eq!(
            serde_json::to_value(&origin).unwrap(),
            serde_json::Value::String(text.to_owned())
        );
    }
}

#[test]
fn an_older_archived_origin_with_a_query_reads_refuses_and_writes_back_unchanged() {
    let text = "https://github.com/acme/app?token=s3cret";
    let origin = read(text);
    assert_eq!(origin.url(), Err(RepoUrlError::Query));
    assert!(!format!("{origin:?}").contains("s3cret"), "{origin:?}");
    assert_eq!(
        serde_json::to_value(&origin).unwrap(),
        serde_json::Value::String(text.to_owned())
    );
}

#[test]
fn an_origin_made_from_a_url_records_the_url() {
    let url = RepoUrl::parse("https://github.com/acme/app").unwrap();
    assert_eq!(ArchivedOrigin::from(url.clone()).url(), Ok(&url));
}

#[test]
fn an_archived_origin_whose_path_reads_as_a_user_a_password_and_a_host_is_refused() {
    for text in [
        "//someone:pl4nt@m1d:n3xt%zz t41l@example.invalid/acme/app",
        "https//someone:pl4nt@m1d:n3xt%zz t41l@example.invalid/acme/app",
    ] {
        let origin = read(text);
        assert_eq!(origin.url(), Err(RepoUrlError::UserInfo), "{text}");
        let printed = format!("{origin:?}");
        for part in ["pl4nt", "m1d", "n3xt", "t41l"] {
            assert!(!printed.contains(part), "{printed}");
        }
    }
}
