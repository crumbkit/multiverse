//! The key that names one object of the run record.

use std::fmt;

use crate::name::{AppName, ProcessName};

/// One object of a run record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ObjectKey {
    /// The keeper of a host process.
    Keeper(AppName, ProcessName),
    /// A host process.
    Process(AppName, ProcessName),
}

impl fmt::Display for ObjectKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Keeper(app, process) => write!(formatter, "the keeper of {app}/{process}"),
            Self::Process(app, process) => write!(formatter, "the process {app}/{process}"),
        }
    }
}
