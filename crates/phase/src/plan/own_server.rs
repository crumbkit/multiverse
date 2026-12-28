//! What the sandbox of a server that the host program itself plans allows
//! beyond its app's permissions.

use serde::{Deserialize, Serialize};

/// Marks a host app as a server that the host program itself plans, such as
/// a local service that several apps of the workspace use. The host program
/// writes it in its own code. [`Permissions`](crate::Permissions) and
/// [`Grant`](crate::Grant) have no field for it, so an app's manifest and a
/// grant cannot ask for it.
///
/// phase runs the processes of such an app under the sandbox or not at all:
/// where this machine offers no sandbox, or the app has no permissions,
/// phase refuses to start them. The folder that the app's source names may
/// lie inside a path that the host program protects with
/// [`Phase::with_protected`](crate::Phase::with_protected). The app may read
/// that folder and write the paths in it that its permissions name, and
/// everything beside the folder stays protected.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct OwnServer {
    /// Whether the server is a GraalVM native program, which opens a named
    /// semaphore, `/cSunMiscSignal-<pid>`, for its signal handlers. The
    /// macOS sandbox then allows the semaphores of that name and no other.
    /// Landlock does not restrict semaphores.
    pub graalvm_signals: bool,
}

impl OwnServer {
    /// Returns the mark of a server, which is a GraalVM native program when
    /// `graalvm_signals` is true.
    #[must_use]
    pub const fn new(graalvm_signals: bool) -> Self {
        Self { graalvm_signals }
    }
}
