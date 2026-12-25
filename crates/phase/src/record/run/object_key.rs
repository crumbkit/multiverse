//! The key that names one object of the run record.

use std::fmt;

use crate::name::{AppName, ProcessName};
use crate::record::DockerName;

/// One object of a run record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ObjectKey {
    /// The keeper of a host process.
    Keeper(AppName, ProcessName),
    /// A host process.
    Process(AppName, ProcessName),
    /// A container process.
    Container(AppName, ProcessName),
    /// A network.
    Network(DockerName),
    /// A volume.
    Volume(DockerName),
}

impl fmt::Display for ObjectKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Keeper(app, process) => write!(formatter, "the keeper of {app}/{process}"),
            Self::Process(app, process) => write!(formatter, "the process {app}/{process}"),
            Self::Container(app, process) => write!(formatter, "the container {app}/{process}"),
            Self::Network(name) => write!(formatter, "the network {name}"),
            Self::Volume(name) => write!(formatter, "the volume {name}"),
        }
    }
}
