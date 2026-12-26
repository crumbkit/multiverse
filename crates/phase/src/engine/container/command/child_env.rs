//! The variables that one docker child gets on top of the host program's
//! own environment.

use std::process::Command;

use crate::engine::container::compose::ComposeEnv;
use crate::env::AppliedEnvironment;

/// The variables that a docker command receives on top of the host
/// program's own environment. Neither implementation implements `Debug`,
/// `Display` or `Serialize`, and each sets its values on the `Command`
/// only.
pub(crate) trait ChildEnv {
    /// Sets the variables on `command`.
    fn set_on(self, command: &mut Command);
}

impl ChildEnv for ComposeEnv {
    fn set_on(self, _command: &mut Command) {}
}

/// The values of a process's resolved environment that reach a `docker
/// compose up` child, each under the private name that `reference`
/// returns for the variable's own name. A variable for which `reference`
/// returns `None` is left out. The child inherits none of the names in
/// `cleared`, which are every private name that the compose file refers
/// to.
pub(crate) struct Referenced<'a> {
    /// The process's resolved environment.
    pub(crate) environment: &'a dyn AppliedEnvironment,
    /// The private name of each variable that reaches the child.
    pub(crate) reference: &'a dyn Fn(&str) -> Option<String>,
    /// The private names that the child does not inherit.
    pub(crate) cleared: &'a [String],
}

impl ChildEnv for Referenced<'_> {
    fn set_on(self, command: &mut Command) {
        for name in self.cleared {
            command.env_remove(name);
        }
        self.environment.apply_as(command, self.reference);
    }
}
