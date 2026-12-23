//! The file that holds a manifest's own tables and declares its
//! processes, once the manifest is part of a workspace's merged manifest.

use super::{Manifest, deployed};
use crate::needs::Holder;

impl Manifest {
    /// Returns the manifest with the needs and provides and the secret
    /// sources of its own file, which a manifest read from one file holds
    /// under [`Holder::Workspace`], held by `holder` in their place. A
    /// checkout's own file marks no provider deployed, because the choice
    /// belongs to the workspace, so its `[deployed.*]` tables are dropped
    /// with a warning. Each of its processes is declared by `holder`.
    #[must_use]
    pub(crate) fn held_by(mut self, holder: Holder) -> Self {
        if let Some(declared) = self.needs.remove(&Holder::Workspace) {
            self.needs.insert(holder.clone(), declared);
        }
        if let Some(sources) = self.secret_sources.remove(&Holder::Workspace) {
            self.secret_sources.insert(holder.clone(), sources);
        }
        if matches!(holder, Holder::Checkout(_))
            && let Some(warning) = deployed::dropped_warning(&self)
        {
            self.warnings.push(warning);
            self.deployed.clear();
        }
        self.declared_by = self
            .processes
            .keys()
            .map(|name| (name.clone(), holder.clone()))
            .collect();
        self
    }
}
