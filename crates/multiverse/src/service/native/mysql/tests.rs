use super::{
    DatabaseProblem, MOST_ACCOUNT_BYTES, account, case_clash, check_database, grant_pattern,
    task_account, url,
};

#[test]
fn a_mysql_service_named_sys_is_refused() {
    for name in [
        "sys",
        "mysql",
        "information_schema",
        "performance_schema",
        "SYS",
    ] {
        assert_eq!(
            check_database(name),
            Err(DatabaseProblem::System {
                name: name.to_owned()
            }),
            "{name}"
        );
    }
    assert_eq!(
        check_database("sys").unwrap_err().to_string(),
        "the database name `sys`, which is one of MySQL's own schemas: mysql, information_schema, performance_schema and sys"
    );
}

#[test]
fn a_mysql_service_named_sys_db_is_admitted() {
    for name in ["sys-db", "api-sys", "mysql-data"] {
        assert_eq!(check_database(name), Ok(()), "{name}");
    }
}

#[test]
fn a_database_name_over_64_bytes_is_refused() {
    let name = format!("{}-db", "a".repeat(62));
    assert_eq!(name.len(), 65);
    let problem = check_database(&name).unwrap_err();
    assert_eq!(problem, DatabaseProblem::TooLong { name: name.clone() });
    assert_eq!(
        problem.to_string(),
        format!("the database name `{name}` of 65 bytes, more than MySQL's limit of 64")
    );
}

#[test]
fn a_database_name_of_64_bytes_is_admitted() {
    let name = format!("{}-db", "a".repeat(61));
    assert_eq!(name.len(), 64);
    assert_eq!(check_database(&name), Ok(()));
}

#[test]
fn two_databases_that_differ_only_in_case_are_refused() {
    let problem = case_clash(["api-db", "Admin-db", "API-db"]).unwrap();
    assert_eq!(
        problem,
        DatabaseProblem::CaseClash {
            name: "API-db".to_owned(),
            other: "api-db".to_owned()
        }
    );
    assert_eq!(
        problem.to_string(),
        "the database name `API-db`, which differs only in case from `api-db`, and MySQL on macOS keeps the two as one database"
    );
}

#[test]
fn two_databases_that_differ_in_more_than_case_are_admitted() {
    assert_eq!(case_clash(["api-db", "admin-db", "api_db"]), None);
}

#[test]
fn an_account_is_the_unit_and_the_database() {
    assert_eq!(account("web", "api-db"), "web.api-db");
    assert_eq!(task_account("api-db"), "mxv-task.api-db");
}

#[test]
fn a_32_byte_account_is_kept_whole() {
    let database = "d".repeat(MOST_ACCOUNT_BYTES - "web.".len());
    let whole = format!("web.{database}");
    assert_eq!(whole.len(), MOST_ACCOUNT_BYTES);
    assert_eq!(account("web", &database), whole);
}

#[test]
fn two_long_accounts_with_one_start_stay_apart() {
    let first = account("api-web", "checkout-with-a-long-name-db");
    let second = account("api-web", "checkout-with-a-long-name-cache");
    assert_ne!(first, second);
    for long in [&first, &second] {
        assert_eq!(long.len(), MOST_ACCOUNT_BYTES, "{long}");
        assert!(long.starts_with("api-web.checkout-with-a-"), "{long}");
        let (_, digest) = long.split_at(MOST_ACCOUNT_BYTES - 8);
        assert!(
            digest.bytes().all(|byte| byte.is_ascii_hexdigit()),
            "{long}"
        );
    }
    assert_eq!(
        first,
        account("api-web", "checkout-with-a-long-name-db"),
        "the same need always gets the same account"
    );
}

#[test]
fn a_33_byte_account_is_shortened_to_32() {
    let database = "d".repeat(MOST_ACCOUNT_BYTES + 1 - "web.".len());
    let shortened = account("web", &database);
    assert_eq!(shortened.len(), MOST_ACCOUNT_BYTES);
    assert_eq!(shortened.as_bytes().get(23), Some(&b'-'));
}

#[test]
fn the_grant_of_api_underscore_db_escapes_its_underscore() {
    assert_eq!(grant_pattern("api_db"), r"api\_db");
    assert_eq!(grant_pattern("api-db"), "api-db");
    assert_eq!(grant_pattern(r"a%b\c"), r"a\%b\\c");
}

#[test]
fn the_url_names_the_account_its_database_and_127_0_0_1() {
    assert_eq!(
        url("api-web.api-db", "secret", "3306", "api-db"),
        "mysql://api-web.api-db:secret@127.0.0.1:3306/api-db"
    );
}
