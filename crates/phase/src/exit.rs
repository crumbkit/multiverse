//! The standard library's exit status of a child that crumbkit-process
//! reaped.

use std::process::ExitStatus;

/// Returns the exit status that `status`, as crumbkit-process reaped it,
/// stands for, so a reader of a child's end keeps the standard library's
/// type. A code keeps its low eight bits, as a Unix wait status holds
/// them, and a signal keeps its number. A status that a later
/// crumbkit-process adds reads as an exit with code 1.
#[must_use]
pub fn exit_status(status: crumbkit_process::Status) -> ExitStatus {
    use std::os::unix::process::ExitStatusExt as _;
    match status {
        crumbkit_process::Status::Signal(signal) => ExitStatus::from_raw(signal & 0x7f),
        crumbkit_process::Status::Code(code) => ExitStatus::from_raw((code & 0xff) << 8),
        _ => ExitStatus::from_raw(1 << 8),
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::process::ExitStatusExt as _;

    use crumbkit_process::Status;

    use super::exit_status;

    #[test]
    fn exit_status_reads_a_code_and_a_signal() {
        assert!(exit_status(Status::Code(0)).success());
        assert_eq!(exit_status(Status::Code(3)).code(), Some(3));
        assert_eq!(exit_status(Status::Code(256 + 3)).code(), Some(3));
        let killed = exit_status(Status::Signal(9));
        assert_eq!(killed.signal(), Some(9));
        assert_eq!(killed.code(), None);
    }
}
