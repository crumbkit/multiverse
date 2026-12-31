//! mxv hides every password that the provisioning sets, whichever plan `up`
//! runs.

use std::collections::BTreeSet;

use super::{APP, PASSWORDS, SHOP, main_of, plan_of, with_inputs, with_secret};
use crate::host_binary::{BinaryRefusal, BinaryRefusalCode};
use crate::masks::Masks;
use crate::phase_plan::{Built, CallerEnvironment, Native, build_services};
use crate::provision::Spec;

/// Returns each password in the SQL that the provisioning of `built` runs with
/// the secret of `native`: each word of 64 hexadecimal digits.
fn passwords(built: &Built, native: &Native) -> BTreeSet<String> {
    let secret = native.secret.as_ref().unwrap();
    let argument = main_of(built, "mxv-provision").run.last().unwrap();
    let spec = Spec::parse(argument).unwrap();
    let postgres = spec.postgres.map(|spec| spec.sql(secret));
    let mysql = spec.mysql.map(|spec| spec.creates(secret));
    postgres
        .iter()
        .chain(&mysql)
        .flat_map(|sql| sql.split(|character: char| !character.is_ascii_hexdigit()))
        .filter(|word| word.len() == 64)
        .map(str::to_owned)
        .collect()
}

/// Returns how many of `passwords` a quote of a log shows when `built` runs.
fn shown(built: &Built, passwords: &BTreeSet<String>) -> usize {
    let masks = Masks::of(built.environment.hidden.iter().cloned());
    passwords
        .iter()
        .filter(|password| masks.hide(password).contains(password.as_str()))
        .count()
}

#[test]
fn every_password_that_the_provisioning_sets_is_hidden_also_the_one_of_the_tasks() {
    let native = with_secret("11");
    // Each manifest has an account for each unit's need and one of the tasks
    // for each database, but for PostgreSQL one of the tasks for all.
    for (text, count) in [(APP, 2), (SHOP, 2), (PASSWORDS, 6)] {
        let built = plan_of(text, native.clone()).unwrap();
        let passwords = passwords(&built, &native);

        assert_eq!(passwords.len(), count, "{text}");
        assert_eq!(shown(&built, &passwords), 0, "{text}");
    }
}

#[test]
fn the_plan_of_the_services_alone_hides_the_same_passwords_also_of_a_server_it_leaves_out() {
    let native = with_secret("11");
    let whole = passwords(&plan_of(PASSWORDS, native.clone()).unwrap(), &native);
    let without_mysql = Native {
        mysql: Some(Err(BinaryRefusal {
            code: BinaryRefusalCode::Missing,
            program: "mysqld",
            message: "no mysqld here".to_owned(),
        })),
        ..native.clone()
    };

    for (native, left_out) in [(native, 0), (without_mysql, 1)] {
        let caller = CallerEnvironment::default();
        let (built, left) = with_inputs(PASSWORDS, native, &caller, |inputs| {
            build_services(inputs, &BTreeSet::new())
        })
        .unwrap();

        assert_eq!(left.len(), left_out);
        assert_eq!(shown(&built, &whole), 0);
    }
}
