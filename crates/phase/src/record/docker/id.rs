//! The id of a docker object, which knows the object's kind.

use super::DockerKind;
use crate::record::run::NetworkId;
use crate::record::{ContainerId, DockerName};

#[cfg(test)]
mod tests;

/// The id of a docker object that `sweep` finds and removes. Its variant
/// is the object's kind, so the id of a network never reaches `docker
/// stop`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum DockerId {
    /// The id of a container.
    Container(ContainerId),
    /// The id of a network.
    Network(NetworkId),
    /// The name of a volume, which is its id.
    Volume(DockerName),
    /// Text that docker printed as the id of an object of `kind` and that
    /// is no id of that kind. docker accepts what it printed, so phase
    /// finds and removes the object by it, and records it nowhere.
    Other {
        /// The object's kind.
        kind: DockerKind,
        /// What docker printed.
        printed: String,
    },
}

impl DockerId {
    /// Returns the id of an object of `kind` that docker printed as
    /// `printed`.
    pub(crate) fn printed(kind: DockerKind, printed: &str) -> Self {
        let text = printed.to_owned();
        let id = match kind {
            DockerKind::Container => ContainerId::try_from(text).ok().map(Self::Container),
            DockerKind::Network => NetworkId::try_from(text).ok().map(Self::Network),
            DockerKind::Volume => DockerName::try_from(text).ok().map(Self::Volume),
            DockerKind::Unknown => None,
        };
        id.unwrap_or_else(|| Self::Other {
            kind,
            printed: printed.to_owned(),
        })
    }

    /// Returns the kind of the object.
    pub(crate) const fn kind(&self) -> DockerKind {
        match self {
            Self::Container(_) => DockerKind::Container,
            Self::Network(_) => DockerKind::Network,
            Self::Volume(_) => DockerKind::Volume,
            Self::Other { kind, .. } => *kind,
        }
    }

    /// Returns the id as text.
    pub(crate) fn as_str(&self) -> &str {
        match self {
            Self::Container(id) => id.as_str(),
            Self::Network(id) => id.as_str(),
            Self::Volume(name) => name.as_str(),
            Self::Other { printed, .. } => printed,
        }
    }

    /// Returns the id when it is a container's.
    pub(crate) fn into_container(self) -> Option<ContainerId> {
        match self {
            Self::Container(id) => Some(id),
            Self::Network(_) | Self::Volume(_) | Self::Other { .. } => None,
        }
    }
}
