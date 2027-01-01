//! The parts of a removal's result that only `mxv remove --archived` fills:
//! the pins, service data, and Keychain secrets.

use std::fmt;

use multiverse::{Archive, in_quotes, printable};

use super::removal_result::{DirectoryFate, LifecycleState, RemovalResult};

impl RemovalResult {
    /// Returns the result of deleting `archive` and `volumes`, which a dry
    /// run only planned when `planned` is set.
    pub(crate) fn of_archive(
        archive: &Archive,
        volumes: Vec<String>,
        warnings: Vec<String>,
        planned: bool,
    ) -> Self {
        Self {
            state: LifecycleState::of(planned),
            name: archive.name.to_string(),
            path: archive.path.display().to_string(),
            directory: DirectoryFate::Missing,
            checkouts: Vec::new(),
            force: false,
            delete_unmerged: false,
            disposable: Vec::new(),
            discarded: Vec::new(),
            containers: Vec::new(),
            volumes,
            services: None,
            manifest_paths: Vec::new(),
            warnings,
            manifest_deleted: None,
            pins: archive
                .checkouts
                .iter()
                .map(|checkout| checkout.pin.clone())
                .collect(),
            of_archive: true,
            secrets: 0,
            planned,
        }
    }

    /// Prints one sentence for each thing that the deletion of an archive
    /// deletes, where `deletes` is the verb in the tense of the run.
    pub(super) fn write_archived(
        &self,
        formatter: &mut fmt::Formatter<'_>,
        deletes: &str,
    ) -> fmt::Result {
        for pin in &self.pins {
            writeln!(formatter, "mxv {deletes} the pin {}.", in_quotes(&pin))?;
        }
        if let Some(path) = &self.services {
            writeln!(
                formatter,
                "mxv {deletes} the service data {}.",
                in_quotes(&path)
            )?;
        }
        if self.planned {
            writeln!(
                formatter,
                "mxv {deletes} any secrets that it saved for the archive's workspace in the login Keychain, when no live workspace uses them."
            )?;
        } else if self.secrets > 0 {
            writeln!(
                formatter,
                "mxv {deletes} the secrets that it saved for the archive's workspace in the login Keychain."
            )?;
        }
        write!(
            formatter,
            "mxv {deletes} the archive {}.",
            printable(&self.name)
        )
    }
}
