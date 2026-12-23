//! The environment of Caddy's process, which holds no variable: phase
//! gives a host process `PATH` and `HOME`.

use std::collections::BTreeSet;
use std::io;
use std::time::{Instant, SystemTime};

use phase::{AppName, AppliedEnvironment, EnvironmentError, EnvironmentSource, ProcessName};

/// The environment of Caddy's process, which holds no variable: phase gives
/// a host process `PATH` and `HOME`.
pub(super) struct NoEnvironment;

impl EnvironmentSource for NoEnvironment {
    fn resolve(
        &self,
        _app: &AppName,
        _process: &ProcessName,
        _deadline: Instant,
    ) -> Result<Box<dyn AppliedEnvironment>, EnvironmentError> {
        Ok(Box::new(NoValues))
    }
}

/// An environment without a variable.
struct NoValues;

impl AppliedEnvironment for NoValues {
    fn names(&self) -> BTreeSet<String> {
        BTreeSet::new()
    }

    fn expires_at(&self) -> Option<SystemTime> {
        None
    }

    fn digest(&self, _key: &[u8; 32]) -> [u8; 32] {
        [0; 32]
    }

    fn apply_as(
        &self,
        _command: &mut std::process::Command,
        _reference: &dyn Fn(&str) -> Option<String>,
    ) {
    }

    fn write_value(&self, _name: &str, _out: &mut dyn io::Write) -> io::Result<()> {
        Err(io::ErrorKind::NotFound.into())
    }
}
