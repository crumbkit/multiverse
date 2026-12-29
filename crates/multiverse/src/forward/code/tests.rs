#![expect(
    clippy::disallowed_methods,
    reason = "the tests write the stand-in programs that they run"
)]

use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;

use super::{RELAY_CODE, is_current};

/// Writes a shell script with `body` as `name` below `dir`, with `mode`, and
/// reports whether it counts as a current relay.
fn current(dir: &Path, name: &str, body: &str, mode: u32) -> bool {
    let program = dir.join(name);
    std::fs::write(&program, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(mode)).unwrap();
    is_current(&program)
}

#[test]
fn a_relay_is_current_only_when_it_exits_0_with_exactly_this_code() {
    let scratch = tempfile::tempdir().unwrap();
    let dir = scratch.path();
    let right = format!("[ \"$*\" = code ] && echo {RELAY_CODE}");
    assert!(current(dir, "right", &right, 0o755));

    let other = "f".repeat(RELAY_CODE.len());
    for (name, body) in [
        ("another-value", format!("echo {other}")),
        ("empty", "exit 0".to_owned()),
        ("text-after", format!("echo {RELAY_CODE}; echo more")),
        ("text-before", format!("echo more; echo {RELAY_CODE}")),
        ("exit-1", format!("echo {RELAY_CODE}; exit 1")),
        ("on-stderr", format!("echo {RELAY_CODE} >&2")),
        ("usage", "echo 'usage: mxv-forward' >&2; exit 2".to_owned()),
    ] {
        assert!(!current(dir, name, &body, 0o755), "{name}");
    }
    assert!(!current(dir, "not-executable", &right, 0o644));
    assert!(!is_current(&dir.join("missing")));
}
