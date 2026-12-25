#![expect(clippy::disallowed_methods, reason = "the tests read the real clock")]

use std::io;
use std::time::{Duration, Instant};

use starmap::{Secret, SecretRef};
use starmap_resolve::{Lookup, SecretError, Slot};

use super::{SECRET_WAIT, Unlock, spoken};
use crate::phase_plan::secrets::stores::{keychain_app, keychain_workspace};

/// The wait of a person at a terminal.
const PERSON: Duration = Duration::from_secs(120);

/// Runs `check` with a lookup of 1Password and one of the Keychain.
fn with_lookups(check: impl FnOnce(&Lookup<'_>, &Lookup<'_>)) {
    let reference = SecretRef::OnePassword("op://acme-staging/shop/token".parse().unwrap());
    let id = "0a1b2c3d4e5f60718293a4b5c6d7e8f9".to_owned();
    let workspace = keychain_workspace(&id.try_into().unwrap());
    let app = keychain_app("api");
    let name = "TOKEN".parse().unwrap();
    let saved = Lookup::Saved {
        slot: Slot::new(&workspace, &app, &name),
    };
    check(&Lookup::reference(&reference), &saved);
}

#[test]
fn the_unlock_wait_is_spent_once() {
    let unlock = Unlock::new(PERSON);
    let start = Instant::now();

    assert_eq!(unlock.deadline(start, false), start + SECRET_WAIT);
    assert_eq!(unlock.deadline(start, true), start + PERSON);
    assert_eq!(unlock.wait(), Some(PERSON));

    unlock.spent(Duration::from_secs(50));
    assert_eq!(unlock.wait(), Some(Duration::from_secs(70)));
    assert_eq!(
        unlock.deadline(start, true),
        start + Duration::from_secs(70)
    );

    unlock.spent(Duration::from_secs(70));
    assert_eq!(unlock.wait(), None, "nobody unlocked it in time");
    assert_eq!(unlock.deadline(start, true), start + SECRET_WAIT);
    with_lookups(|reference, saved| {
        assert!(matches!(
            unlock.refuses(reference),
            Some(SecretError::Deadline)
        ));
        assert!(unlock.refuses(saved).is_none(), "the Keychain is read");
    });
    assert_eq!(
        unlock.not_unlocked().as_deref(),
        Some("1Password was not unlocked within 2 minutes")
    );
}

#[test]
fn time_that_no_read_of_1password_takes_leaves_the_whole_wait() {
    let unlock = Unlock::new(PERSON);
    let start = Instant::now();
    assert_eq!(unlock.deadline(start, true), start + PERSON);

    // A build of an hour runs between two reads.
    let later = start + Duration::from_secs(3600);

    assert_eq!(unlock.wait(), Some(PERSON));
    assert_eq!(unlock.deadline(later, true), later + PERSON);
}

#[test]
fn a_wait_of_less_than_a_second_is_over_so_no_line_names_0_seconds() {
    let unlock = Unlock::new(SECRET_WAIT);

    unlock.spent(SECRET_WAIT - Duration::from_millis(1));

    assert_eq!(unlock.wait(), None);
}

#[test]
fn each_unit_has_its_own_time_once_1password_answered() {
    for answer in [
        Ok(Secret::new("made-up".to_owned())),
        Err(SecretError::NotFound),
    ] {
        let unlock = Unlock::new(PERSON);
        let start = Instant::now();
        assert_eq!(unlock.deadline(start, true), start + PERSON);

        with_lookups(|reference, _| unlock.heard(reference, &answer));

        assert_eq!(unlock.deadline(start, true), start + SECRET_WAIT);
        assert_eq!(unlock.wait(), Some(SECRET_WAIT));
        unlock.ran_out();
        assert_eq!(unlock.not_unlocked(), None, "it was unlocked before");
    }
}

#[test]
fn a_value_of_the_keychain_does_not_end_the_wait_for_the_unlock() {
    let unlock = Unlock::new(PERSON);
    let start = Instant::now();

    with_lookups(|_, saved| unlock.heard(saved, &Ok(Secret::new("made-up".to_owned()))));

    assert_eq!(unlock.deadline(start, true), start + PERSON);
}

#[test]
fn a_store_that_refused_is_asked_no_more_and_the_other_one_still_is() {
    let op = |line: &str| SecretError::Program(io::Error::other(line.to_owned()));
    for refused in [
        SecretError::Locked,
        SecretError::Denied,
        SecretError::Deadline,
        op("op read exited with exit status: 1: [ERROR] Authorization timeout"),
        op("a run of op failed and printed: please sign in to continue"),
    ] {
        let shown = refused.to_string();
        let unlock = Unlock::new(PERSON);
        with_lookups(|reference, saved| {
            unlock.heard(reference, &Err(refused));
            assert!(unlock.refuses(reference).is_some(), "{shown}");
            assert!(unlock.refuses(saved).is_none(), "{shown}");
        });
    }
    let unlock = Unlock::new(PERSON);
    with_lookups(|reference, saved| {
        unlock.heard(saved, &Err(SecretError::Locked));
        assert!(unlock.refuses(saved).is_some());
        assert!(unlock.refuses(reference).is_none());
    });
}

#[test]
fn a_failure_that_is_no_refusal_lets_the_next_unit_read() {
    for failed in [
        SecretError::NotFound,
        SecretError::Unsupported,
        SecretError::Program(io::Error::from(io::ErrorKind::NotFound)),
        SecretError::Program(io::Error::other(
            "op read exited with exit status: 1: no vault",
        )),
    ] {
        let unlock = Unlock::new(PERSON);
        with_lookups(|reference, _| {
            unlock.heard(reference, &Err(failed));
            assert!(unlock.refuses(reference).is_none());
        });
    }
}

#[test]
fn a_wait_is_spoken_in_whole_minutes_or_in_seconds() {
    let words = |seconds| spoken(Duration::from_secs(seconds));

    assert_eq!(words(120), "2 minutes");
    assert_eq!(words(60), "1 minute");
    assert_eq!(words(90), "90 seconds");
    assert_eq!(words(20), "20 seconds");
    assert_eq!(words(1), "1 second");
    assert_eq!(spoken(Duration::from_millis(19_400)), "20 seconds");
}
