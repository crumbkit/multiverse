use super::{BadName, WorkspaceName};

fn parse(text: &str) -> Result<WorkspaceName, BadName> {
    text.parse()
}

#[test]
fn a_name_of_letters_digits_dashes_underscores_and_dots_is_accepted() {
    assert_eq!(
        parse("reading-list_2.b").unwrap().as_str(),
        "reading-list_2.b"
    );
}

#[test]
fn an_empty_name_is_refused() {
    assert_eq!(parse(""), Err(BadName::Empty));
}

#[test]
fn a_name_longer_than_64_bytes_is_refused() {
    assert_eq!(parse(&"a".repeat(65)), Err(BadName::TooLong));
    assert!(parse(&"a".repeat(64)).is_ok());
}

#[test]
fn a_name_that_starts_with_a_dash_or_a_dot_is_refused() {
    assert_eq!(parse("-x"), Err(BadName::BadStart));
    assert_eq!(parse(".x"), Err(BadName::BadStart));
}

#[test]
fn a_name_with_a_slash_or_a_space_is_refused() {
    assert_eq!(
        parse("a/b").unwrap_err().to_string(),
        "the name holds the character '/'"
    );
    assert_eq!(
        parse("a b").unwrap_err().to_string(),
        "the name holds the character ' '"
    );
}

#[test]
fn a_name_that_git_refuses_as_a_branch_is_refused() {
    assert_eq!(parse("a..b"), Err(BadName::BadDots));
    assert_eq!(parse("a."), Err(BadName::BadDots));
    assert_eq!(parse("a.lock"), Err(BadName::BadDots));
}

#[test]
fn a_name_reads_back_from_json_only_through_the_checks() {
    let name: WorkspaceName = serde_json::from_str("\"app\"").unwrap();
    assert_eq!(name.as_str(), "app");
    assert!(serde_json::from_str::<WorkspaceName>("\"a/b\"").is_err());
}

#[test]
fn a_name_with_an_uppercase_letter_is_refused_so_names_never_alias_on_a_case_insensitive_disk() {
    assert_eq!(
        parse("Reading-list").unwrap_err().to_string(),
        "the name holds the uppercase letter 'R'"
    );
}

#[test]
fn head_is_refused_before_any_record_is_written() {
    assert!(parse("HEAD").is_err());
}

#[test]
fn a_unit_name_holds_letters_digits_dashes_and_underscores_and_starts_with_a_letter_or_a_digit() {
    for good in ["api", "web-1", "a_b", "0db", &"a".repeat(64)] {
        assert!(super::is_unit_name(good), "{good:?}");
    }
    for bad in [
        "",
        "-api",
        "_api",
        "a.b",
        "a b",
        "a/b",
        "Ä",
        &"a".repeat(65),
    ] {
        assert!(!super::is_unit_name(bad), "{bad:?}");
    }
}

#[test]
fn a_name_in_one_case_of_at_most_32_bytes_is_quoted_in_backticks() {
    for name in [
        "api-server",
        "postgres.16",
        "RUST_LOG",
        "a",
        &"b".repeat(32),
    ] {
        assert!(super::is_quotable(name), "{name}");
        assert_eq!(super::quoted(name).to_string(), format!("`{name}`"));
    }
}

#[test]
fn a_reference_a_url_a_mixed_case_token_or_a_long_name_is_not_quoted() {
    for text in [
        "",
        "op://Vault/Item/FAKESECRET1",
        "op:FAKESECRET2",
        "https://u:FAKEPASS3@h.example.com",
        "u:FAKEPASS4@host",
        "tok_FAKESECRETabcdefABCDEF0123456789abcd",
        "GHP_FAKEUNITNAME5abc",
        "fakesecret0123456789abcdef0123456789abcdef",
        "a b",
        "a/b",
        &"b".repeat(33),
    ] {
        assert!(!super::is_quotable(text), "{text}");
        assert_eq!(super::quoted(text).to_string(), "(not quoted)", "{text}");
    }
}

#[test]
fn a_path_is_quoted_only_when_each_of_its_names_is_quotable() {
    use std::path::Path;
    for path in ["cli/starmap.toml", "/data", "./web/", "../api"] {
        assert_eq!(
            super::quoted_path(Path::new(path)).to_string(),
            format!("`{path}`"),
            "{path}"
        );
    }
    for path in [
        "",
        "op:/Vault/FAKESTAR6",
        "https:/u:FAKEPASS100@h/starmap.toml",
        "/u:FAKEPASS80@h/x",
        "target/**",
    ] {
        assert_eq!(
            super::quoted_path(Path::new(path)).to_string(),
            "(not quoted)",
            "{path}"
        );
    }
}

#[test]
fn a_path_of_at_most_104_bytes_is_quoted_and_a_longer_one_is_not() {
    use std::path::PathBuf;
    // Three names of 25 bytes, a last name of 26 bytes and three slashes
    // make 104 bytes, and one more byte in the last name makes 105. Each
    // name is quotable on its own.
    let name = "a".repeat(25);
    let last = "a".repeat(21);
    let at_most: PathBuf = [name.as_str(), &name, &name, &format!("{last}.toml")]
        .iter()
        .collect();
    assert_eq!(at_most.as_os_str().len(), 104);
    assert_eq!(
        super::quoted_path(&at_most).to_string(),
        format!("`{}`", at_most.display())
    );
    let longer: PathBuf = [name.as_str(), &name, &name, &format!("{last}a.toml")]
        .iter()
        .collect();
    assert_eq!(longer.as_os_str().len(), 105);
    assert_eq!(super::quoted_path(&longer).to_string(), "(not quoted)");
    assert!(!super::quoted_path(&longer).is_quotable());
}
