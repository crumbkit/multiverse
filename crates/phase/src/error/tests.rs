use std::io;
use std::time::Duration;

use super::PhaseError;

/// A value with a quotation mark, backticks, a line feed and a format character.
const VALUE: &str = "x\"y `q` z\n\u{202e}";

/// Returns each error that holds a path or a version that phase did not
/// write.
fn errors() -> Vec<PhaseError> {
    let workspace = || "ws-1".to_owned().try_into().unwrap();
    vec![
        PhaseError::RecordUnreadable {
            workspace: workspace(),
            path: VALUE.into(),
            reason: "it is no record".to_owned(),
        },
        PhaseError::NewerRecord {
            workspace: workspace(),
            path: VALUE.into(),
            schema: VALUE.to_owned(),
        },
        PhaseError::GrantsUnreadable {
            path: VALUE.into(),
            reason: "it is no grant".to_owned(),
        },
        PhaseError::NewerGrants {
            path: VALUE.into(),
            schema: VALUE.to_owned(),
        },
        PhaseError::GrantsBusy {
            path: VALUE.into(),
            waited: Duration::from_secs(1),
        },
        PhaseError::StateUnwritable {
            path: VALUE.into(),
            source: io::ErrorKind::PermissionDenied.into(),
        },
        PhaseError::LogUnreadable {
            path: VALUE.into(),
            source: io::ErrorKind::PermissionDenied.into(),
        },
    ]
}

#[test]
fn an_error_shows_each_value_that_phase_did_not_write_in_quotation_marks() {
    for error in errors() {
        let text = error.to_string();
        for raw in ["x\"y", "`q", "\n", "\u{202e}"] {
            assert!(!text.contains(raw), "{raw:?}: {text}");
        }
        assert!(
            text.contains("\"x\\\"y \\u{60}q\\u{60} z\\u{a}\\u{202e}\""),
            "{text}"
        );
    }
}
