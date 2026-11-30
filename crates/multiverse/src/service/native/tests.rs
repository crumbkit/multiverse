use std::collections::BTreeMap;

use crate::disk::service_data::ServiceSecret;
use crate::service::{Login, Service, ServiceKind, ServiceValue, variables};

fn ports() -> BTreeMap<String, u16> {
    BTreeMap::from([
        ("mxv-postgres".to_owned(), 41_002),
        ("mxv-aws".to_owned(), 41_001),
    ])
}

fn postgres(variable: &str) -> Service {
    let mut service = Service::new(ServiceKind::Postgres);
    service
        .env
        .insert(variable.to_owned(), ServiceValue::parse("{url}").unwrap());
    service
}

fn secret() -> ServiceSecret {
    ServiceSecret::from_bytes([3; 32])
}

#[test]
fn a_process_that_needs_one_postgres_service_gets_its_url_and_libpqs_variables() {
    let db = postgres("DATABASE_URL");
    let name = "db".to_owned();
    let secret = secret();
    let login = Login::of("web", Some(&secret));
    let password = secret.password("web");
    let got = variables([(&name, &db)], &ports(), &login);
    let url = format!("postgres://web:{}@127.0.0.1:41002/db", password.reveal());
    let expected: BTreeMap<String, String> = [
        ("DATABASE_URL", url.as_str()),
        ("PGDATABASE", "db"),
        ("PGHOST", "127.0.0.1"),
        ("PGPASSWORD", password.reveal()),
        ("PGPORT", "41002"),
        ("PGUSER", "web"),
    ]
    .into_iter()
    .map(|(name, value)| (name.to_owned(), value.to_owned()))
    .collect();
    assert_eq!(got, expected);
}

#[test]
fn a_process_that_needs_only_postgres_gets_no_aws_variables() {
    let db = postgres("DATABASE_URL");
    let name = "db".to_owned();
    let got = variables([(&name, &db)], &ports(), &Login::of("web", None));
    assert!(
        got.keys().all(|variable| !variable.starts_with("AWS_")),
        "{got:?}"
    );
}

#[test]
fn a_process_that_needs_s3_gets_them() {
    let db = postgres("DATABASE_URL");
    let files = Service::new(ServiceKind::S3);
    let (db_name, files_name) = ("db".to_owned(), "files".to_owned());
    let got = variables(
        [(&db_name, &db), (&files_name, &files)],
        &ports(),
        &Login::of("web", None),
    );
    assert_eq!(got["AWS_ENDPOINT_URL_S3"], "http://127.0.0.1:41001");
    assert_eq!(got["AWS_ACCESS_KEY_ID"], "test");
    assert_eq!(got["PGDATABASE"], "db");
}

#[test]
fn a_process_that_needs_two_postgres_services_gets_each_url_and_no_libpq_variables() {
    let (main, audit) = (postgres("DATABASE_URL"), postgres("AUDIT_URL"));
    let (main_name, audit_name) = ("main".to_owned(), "audit".to_owned());
    let got = variables(
        [(&main_name, &main), (&audit_name, &audit)],
        &ports(),
        &Login::of("web", None),
    );
    assert_eq!(
        got.keys().map(String::as_str).collect::<Vec<_>>(),
        ["AUDIT_URL", "DATABASE_URL"]
    );
    assert!(got["DATABASE_URL"].ends_with("/main"));
    assert!(got["AUDIT_URL"].ends_with("/audit"));
}

#[test]
fn without_a_secret_the_password_renders_as_a_placeholder() {
    let db = postgres("DATABASE_URL");
    let name = "db".to_owned();
    let got = variables([(&name, &db)], &BTreeMap::new(), &Login::listed());
    assert_eq!(
        got["DATABASE_URL"],
        "postgres://<role>:<password>@127.0.0.1:<port>/db"
    );
    assert_eq!(got["PGPASSWORD"], "<password>");
}

#[test]
fn two_roles_get_different_passwords_and_one_role_the_same_each_time() {
    let secret = secret();
    let db = postgres("DATABASE_URL");
    let name = "db".to_owned();
    let url = |role: &str| {
        variables([(&name, &db)], &ports(), &Login::of(role, Some(&secret)))["DATABASE_URL"].clone()
    };
    assert_eq!(url("web"), url("web"));
    assert_ne!(url("web"), url("worker"));
}
