use signal_hook::consts::{SIGHUP, SIGINT, SIGQUIT, SIGTERM};

use super::{Kind, cancels};

#[test]
fn only_sigterm_cancels_a_task() {
    let table = [
        (Kind::Build, SIGINT, true),
        (Kind::Build, SIGHUP, true),
        (Kind::Build, SIGQUIT, true),
        (Kind::Build, SIGTERM, false),
        (Kind::Task, SIGINT, false),
        (Kind::Task, SIGHUP, false),
        (Kind::Task, SIGQUIT, false),
        (Kind::Task, SIGTERM, true),
        (Kind::Command, SIGINT, false),
        (Kind::Command, SIGHUP, false),
        (Kind::Command, SIGQUIT, false),
        (Kind::Command, SIGTERM, false),
    ];
    for (kind, signal, expected) in table {
        assert_eq!(cancels(kind, signal), expected, "{kind:?} on {signal}");
    }
}
