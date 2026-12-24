use super::{
    AssetName, BadSourceText, GithubRepository, ImageReference, MOST_IMAGE_BYTES,
    MOST_REPOSITORY_BYTES, MOST_VERSION_BYTES, Version,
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
fn an_image_reference_accepts_a_pinned_tag_or_a_digest() {
    assert!("postgres:17".parse::<ImageReference>().is_ok());
    assert!(
        "registry.example:5000/team/db:1.2"
            .parse::<ImageReference>()
            .is_ok()
    );
    assert!(
        "postgres@sha256:0000000000000000000000000000000000000000000000000000000000000000"
            .parse::<ImageReference>()
            .is_ok()
    );
}

#[test]
fn an_image_reference_refuses_an_image_without_a_tag_or_tagged_latest() {
    assert_eq!(
        "postgres".parse::<ImageReference>(),
        Err(BadSourceText::Unpinned)
    );
    assert_eq!(
        "postgres:latest".parse::<ImageReference>(),
        Err(BadSourceText::Unpinned)
    );
    assert_eq!(
        "registry.example:5000/db".parse::<ImageReference>(),
        Err(BadSourceText::Unpinned)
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
fn an_image_digest_is_sha256_followed_by_64_lowercase_hex_digits() {
    let digest = "0123456789abcdef".repeat(4);
    assert!(
        format!("postgres@sha256:{digest}")
            .parse::<ImageReference>()
            .is_ok()
    );
    assert!(
        format!("postgres:17@sha256:{digest}")
            .parse::<ImageReference>()
            .is_ok()
    );
    for text in [
        "postgres@sha256:abc".to_owned(),
        format!("postgres@sha512:{digest}"),
        format!("postgres@sha256:{}", digest.to_uppercase()),
        "postgres@".to_owned(),
        format!("@sha256:{digest}"),
    ] {
        assert_eq!(
            text.parse::<ImageReference>(),
            Err(BadSourceText::Unpinned),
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
    assert_eq!(
        "postgres:latest é".parse::<ImageReference>(),
        Err(BadSourceText::BadCharacter(' '))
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
    let image = format!("a:{}", "1".repeat(MOST_IMAGE_BYTES - 2));
    assert!(image.parse::<ImageReference>().is_ok());
    assert_eq!(
        format!("{image}1").parse::<ImageReference>(),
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
