//! What the deletion of an archive deletes besides its record and its pins,
//! read before the question. `mxv remove --archived` and `mxv clean --expire`
//! both plan with it.

use std::path::PathBuf;

use multiverse::{Archive, Backend, Lifecycle};

use crate::environment::Environment;
use crate::failures::MxvFailure;

/// What the deletion of one archive deletes besides its record and its pins.
pub(crate) struct Deletion {
    /// The directory of the service data, or `None` when there is none or a
    /// live workspace uses it.
    pub(crate) services: Option<PathBuf>,
    /// A warning for each thing that stays.
    pub(crate) warnings: Vec<String>,
}

impl Deletion {
    /// Reads what the deletion of `archive` deletes, and changes nothing.
    ///
    /// # Errors
    ///
    /// Returns the failure to read the workspace records.
    pub(crate) fn plan<B: Backend>(
        environment: &Environment,
        lifecycle: &Lifecycle<'_, B>,
        archive: &Archive,
    ) -> Result<Self, crumbkit::Error> {
        // The service data is a live workspace's while one has the archive's
        // stable id, and the deletion keeps it then.
        let services = if lifecycle
            .workspace_in_use(archive)
            .map_err(MxvFailure::from)?
            .is_none()
        {
            crate::verbs::service_dir(environment, archive.workspace_id.as_ref())?
        } else {
            None
        };
        Ok(Self {
            services,
            warnings: Vec::new(),
        })
    }
}
