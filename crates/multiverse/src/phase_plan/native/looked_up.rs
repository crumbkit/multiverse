//! What one command found of the host's servers, kept so that the plans it
//! builds run each server's version command once.
//!
//! mxv makes its [`Runs`](crate::Runs), which hold the store, inside each
//! command, so nothing that is kept here outlives the command.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use super::{Native, extensions};
use crate::disk::service_data::ServiceData;
use crate::manifest::Manifest;
use crate::phase_plan::CallerEnvironment;
use crate::service::{Backend, Extension};

/// What a lookup depends on besides the caller's environment: the directory
/// that it runs in, the backends whose servers it looks for, and the
/// extensions that it looks for in the PostgreSQL.
type Asked = (PathBuf, BTreeSet<Backend>, BTreeSet<Extension>);

/// The servers that the plans of one [`Runs`](crate::Runs) and of its clones
/// found, by what each lookup depends on. All of them were looked up in one
/// caller's environment, so a change of the environment needs a new store.
#[derive(Clone, Debug, Default)]
pub(crate) struct LookedUp(Arc<Mutex<BTreeMap<Asked, Native>>>);

impl LookedUp {
    /// Returns what a plan of `manifest` needs of the host and the service
    /// data `data`: each server that its services need, looked up with the
    /// environment of `caller` in `cwd` unless an earlier plan found it, and
    /// the secret that `data` holds now. An `up` can write the secret between
    /// two plans, so this reads it each time and keeps it nowhere.
    ///
    /// It keeps a lookup only when it refused no server and `initdb` answered,
    /// so a command that failed once runs again for the next plan.
    pub(crate) fn native(
        &self,
        manifest: &Manifest,
        caller: &CallerEnvironment,
        cwd: &Path,
        data: Option<ServiceData>,
    ) -> Native {
        let backends = manifest.backends();
        let extensions = extensions::named(manifest);
        let asked = (cwd.to_path_buf(), backends.clone(), extensions);
        let found = self.held().get(&asked).cloned();
        let servers = found.unwrap_or_else(|| {
            let (servers, answered) = Native::servers(&backends, &asked.2, caller, cwd);
            if answered {
                self.held().insert(asked, servers.clone());
            }
            servers
        });
        servers.with_data(&backends, data)
    }

    /// Forgets every server, because a program of the host may have changed.
    pub(crate) fn forget(&self) {
        self.held().clear();
    }

    /// Returns the kept lookups.
    fn held(&self) -> MutexGuard<'_, BTreeMap<Asked, Native>> {
        // BASE-50: each holder reads, inserts or removes whole lookups in one
        // step, so a poisoned map still holds only whole ones.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
