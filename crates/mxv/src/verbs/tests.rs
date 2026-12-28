use super::remove::outside_clause;
use super::services_clause;

#[test]
fn a_removal_question_names_the_process_outside_phase() {
    let clause = outside_clause(Some(
        "process 42 outside phase works in it, in /w/app".to_owned(),
    ));
    assert_eq!(
        clause,
        " It is in use: process 42 outside phase works in it, in /w/app."
    );
}

#[test]
fn a_removal_question_with_no_outside_process_adds_nothing() {
    assert_eq!(outside_clause(None), "");
}

#[test]
fn a_removal_question_names_the_servers_whose_databases_the_service_data_holds() {
    let dir = tempfile::tempdir().unwrap();
    let shown = dir.path().display();
    std::fs::create_dir(dir.path().join("mysql")).unwrap();
    assert_eq!(
        services_clause(Some(dir.path())),
        format!(" It deletes the service data \"{shown}\", with the workspace's MySQL databases.")
    );
    std::fs::create_dir(dir.path().join("postgres")).unwrap();
    assert_eq!(
        services_clause(Some(dir.path())),
        format!(
            " It deletes the service data \"{shown}\", with the workspace's PostgreSQL and MySQL databases."
        )
    );
}

#[test]
fn a_removal_question_without_mysql_data_keeps_its_postgresql_words() {
    let dir = tempfile::tempdir().unwrap();
    let shown = dir.path().display();
    std::fs::create_dir(dir.path().join("postgres")).unwrap();
    assert_eq!(
        services_clause(Some(dir.path())),
        format!(
            " It deletes the service data \"{shown}\", with the workspace's PostgreSQL databases."
        )
    );
}

#[test]
fn a_removal_question_names_no_databases_when_the_service_data_holds_none() {
    let dir = tempfile::tempdir().unwrap();
    let shown = dir.path().display();
    for held in ["redis", "aws"] {
        std::fs::create_dir(dir.path().join(held)).unwrap();
    }
    assert_eq!(
        services_clause(Some(dir.path())),
        format!(" It deletes the service data \"{shown}\".")
    );
}
