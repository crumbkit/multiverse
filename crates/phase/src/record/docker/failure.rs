//! The two ways in which a Docker call fails.

/// How a Docker call failed, which [`DockerError::kind`] returns.
///
/// [`DockerError::kind`]: super::DockerError::kind
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum DockerFailure {
    /// Docker did not answer, so phase cannot tell what exists.
    Unavailable,
    /// Docker answered and refused the call, such as a removal of a
    /// container that another program holds.
    Refused,
}
