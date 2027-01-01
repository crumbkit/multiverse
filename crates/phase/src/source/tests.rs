use super::{
    AssetName, BadSourceText, GithubRepository, MOST_REPOSITORY_BYTES, MOST_VERSION_BYTES, Version,
};

#[test]
fn a_version_accepts_a_release_tag() {
    let version: Version = "v1.2.0-rc.1+build_7".parse().unwrap();
    assert_eq!(version.as_str(), "v1.2.0-rc.1+build_7");
}

#[test]
fn a_version_refuses_whitespace_and_slashes() {
    assert_eq!(
        "v1 2".parse::<Version>(),
        Err(BadSourceText::BadCharacter(' '))
    );
    assert_eq!(
        "v1/2".parse::<Version>(),
        Err(BadSourceText::BadCharacter('/'))
    );
    assert_eq!("".parse::<Version>(), Err(BadSourceText::Empty));
}

#[test]
fn a_github_repository_is_an_owner_and_a_name() {
    let repository: GithubRepository = "crumbkit/example-api".parse().unwrap();
    assert_eq!(repository.owner(), "crumbkit");
    assert_eq!(repository.name(), "example-api");
}

#[test]
fn a_github_repository_refuses_text_without_exactly_one_slash() {
    assert_eq!(
        "crumbkit".parse::<GithubRepository>(),
        Err(BadSourceText::NotOwnerAndName)
    );
    assert_eq!(
        "a/b/c".parse::<GithubRepository>(),
        Err(BadSourceText::NotOwnerAndName)
    );
    assert_eq!(
        "/b".parse::<GithubRepository>(),
        Err(BadSourceText::NotOwnerAndName)
    );
}

#[test]
fn a_version_starts_with_a_letter_or_a_digit() {
    assert_eq!(".1".parse::<Version>(), Err(BadSourceText::BadStart));
    assert_eq!("-rc".parse::<Version>(), Err(BadSourceText::BadStart));
}

#[test]
fn a_github_repository_refuses_a_dot_or_two_dots_as_either_part() {
    for text in ["./api", "../api", "crumbkit/.", "crumbkit/.."] {
        assert_eq!(
            text.parse::<GithubRepository>(),
            Err(BadSourceText::NotOwnerAndName),
            "{text}"
        );
    }
}

#[test]
fn a_source_text_that_breaks_two_rules_reports_the_first_in_a_fixed_order() {
    let long = "é".repeat(MOST_VERSION_BYTES);
    let cases = [
        (long.as_str(), BadSourceText::TooLong),
        (".é", BadSourceText::BadCharacter('é')),
        ("é", BadSourceText::BadCharacter('é')),
        (".1", BadSourceText::BadStart),
    ];
    for (text, reason) in cases {
        assert_eq!(text.parse::<Version>(), Err(reason), "{text}");
    }
    assert_eq!(
        "a/b/é".parse::<GithubRepository>(),
        Err(BadSourceText::BadCharacter('é'))
    );
}

#[test]
fn a_source_text_may_be_as_long_as_its_limit_and_no_longer() {
    let version = "1".repeat(MOST_VERSION_BYTES);
    assert!(version.parse::<Version>().is_ok());
    assert_eq!(
        format!("{version}1").parse::<Version>(),
        Err(BadSourceText::TooLong)
    );
    let repository = format!("a/{}", "b".repeat(MOST_REPOSITORY_BYTES - 2));
    assert!(repository.parse::<GithubRepository>().is_ok());
    assert_eq!(
        format!("{repository}b").parse::<GithubRepository>(),
        Err(BadSourceText::TooLong)
    );
}

#[test]
fn an_asset_name_refuses_empty_text_dots_and_a_slash() {
    for text in ["", ".", "..", "/", "dist/api.tar.gz"] {
        assert_eq!(
            text.parse::<AssetName>(),
            Err(BadSourceText::BadFileName),
            "{text:?}"
        );
    }
    for text in ["example-api-{target}.tar.gz", "...", "an asset é"] {
        assert_eq!(text.parse::<AssetName>().unwrap().as_str(), text);
    }
}
