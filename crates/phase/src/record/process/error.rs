//! The failure to read the process table.

use std::fmt;

#[cfg(target_os = "macos")]
use super::darwin;
use crate::error::PhaseError;

/// A failure to read the process table.
#[derive(Debug)]
#[non_exhaustive]
pub enum ProcessError {
    /// The process table, or a file of it, cannot be read.
    #[non_exhaustive]
    Table {
        /// What failed.
        message: String,
    },
    /// A libproc call wrote a struct of another size than the one that
    /// phase reads, so this macOS's structs differ from those phase knows.
    #[non_exhaustive]
    Unsupported {
        /// The call, such as `proc_pidinfo(PROC_PIDTBSDINFO)`.
        call: &'static str,
        /// The process that the call was about, or 0 for a call about every
        /// process.
        pid: u32,
        /// The bytes that the call wrote.
        written: usize,
        /// The bytes of the struct that phase reads.
        expected: usize,
    },
}

impl ProcessError {
    /// Returns the failure of a table that cannot be read, which `message`
    /// describes.
    pub(crate) const fn table(message: String) -> Self {
        Self::Table { message }
    }
}

impl fmt::Display for ProcessError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Table { message } => formatter.write_str(message),
            Self::Unsupported {
                call,
                pid,
                written,
                expected,
            } => write!(
                formatter,
                "{call} for the process {pid} wrote {written} bytes, and phase reads a struct of {expected}"
            ),
        }
    }
}

impl std::error::Error for ProcessError {}

impl From<ProcessError> for PhaseError {
    fn from(error: ProcessError) -> Self {
        Self::ProcessTable {
            message: error.to_string(),
        }
    }
}

/// Returns the failure of a libproc call about `pid` that gave no struct.
#[cfg(target_os = "macos")]
pub(crate) fn darwin_error(failure: &darwin::Failure, pid: u32) -> ProcessError {
    match failure {
        darwin::Failure::Size {
            call,
            written,
            expected,
        } => ProcessError::Unsupported {
            call,
            pid,
            written: *written,
            expected: *expected,
        },
        darwin::Failure::Os(error) => {
            ProcessError::table(format!("libproc cannot read the process {pid}: {error}"))
        }
        darwin::Failure::Growing { call, tries } => ProcessError::table(format!(
            "{call} filled every buffer in {tries} tries, because the list kept growing"
        )),
    }
}
