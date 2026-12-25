//! The secrets of one repository that a person is asked to grant.

use std::collections::BTreeMap;
use std::path::PathBuf;

use phase::{AppName, GrantScope, SecretRequest};

use crate::phase_plan::secrets::AskedSecret;

/// The secrets that the host units or a task of a repository read and that no
/// person has granted, which [`Runs::secret_granting`] and
/// [`Runs::task_secret_granting`] return. Only [`Runs::grant_secrets`] adds them to the repository's secret grant.
///
/// [`Runs::secret_granting`]: crate::Runs::secret_granting
/// [`Runs::task_secret_granting`]: crate::Runs::task_secret_granting
/// [`Runs::grant_secrets`]: crate::Runs::grant_secrets
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SecretAsk {
    /// The repositories whose grant the units share.
    pub(super) scope: GrantScope,
    /// The repository's name as a person knows it, such as its folder.
    pub(super) repository: String,
    /// The reads that a yes grants, by app, with the checkout of each app.
    pub(super) reads: BTreeMap<AppName, SecretRequest>,
    /// Each secret, for the question, in the units' start order.
    pub(super) secrets: Vec<AskedSecret>,
}

impl SecretAsk {
    /// Returns the ask of `secrets` for the repositories of `scope`, named
    /// `repository`, whose yes grants `reads`.
    pub(in crate::runs::phased) const fn new(
        scope: GrantScope,
        repository: String,
        reads: BTreeMap<AppName, SecretRequest>,
        secrets: Vec<AskedSecret>,
    ) -> Self {
        Self {
            scope,
            repository,
            reads,
            secrets,
        }
    }

    /// Returns the repository's name, such as its folder name.
    #[must_use]
    pub fn repository(&self) -> &str {
        &self.repository
    }

    /// Returns the source directories of the repositories, sorted.
    #[must_use]
    pub fn paths(&self) -> &[PathBuf] {
        self.scope.paths()
    }

    /// Returns each secret that the question names: the unit or task, the
    /// variable, the store, the reference and the file that names it.
    #[must_use]
    pub fn secrets(&self) -> &[AskedSecret] {
        &self.secrets
    }

    /// Returns `other` without each read whose approval this ask already holds,
    /// as [`AskedSecret::same_read`] says, or `None` when it holds them all. Such a
    /// read is required when either of the two requires it. An ask of other
    /// repositories comes back whole.
    #[must_use]
    pub fn take_held(&mut self, mut other: Self) -> Option<Self> {
        if self.scope != other.scope {
            return Some(other);
        }
        other.secrets.retain(|asked| {
            let held = self.secrets.iter_mut().find(|mine| mine.same_read(asked));
            held.is_none_or(|mine| {
                mine.required |= asked.required;
                false
            })
        });
        other.reads.retain(|app, request| {
            let mine = self.reads.get(app);
            let mine = mine.filter(|mine| mine.place() == request.place());
            let mine = mine.map_or(&[][..], SecretRequest::reads);
            let left = request.reads().iter().filter(|read| !mine.contains(read));
            let left: Vec<_> = left.cloned().collect();
            *request = SecretRequest::new(left, request.place().cloned());
            !request.reads().is_empty()
        });
        (!other.reads.is_empty()).then_some(other)
    }

    /// Adds each read of `other` that this ask lacks when `other` is the ask
    /// of the same repositories, such as that of another workspace of them,
    /// and reports whether it did. A secret that either of the two requires
    /// is required. The ask of other repositories changes nothing, and
    /// neither does one that reads a secret for an app of another checkout
    /// than the same app here, because one request names one checkout.
    pub fn merge(&mut self, other: &Self) -> bool {
        let elsewhere = other.reads.iter().any(|(app, request)| {
            let mine = self.reads.get(app);
            mine.is_some_and(|mine| mine.place() != request.place())
        });
        if self.scope != other.scope || elsewhere {
            return false;
        }
        for (app, request) in &other.reads {
            let mine = self.reads.get(app).map_or(&[][..], SecretRequest::reads);
            let added = request.reads().iter().filter(|read| !mine.contains(read));
            let reads = mine.iter().chain(added).cloned().collect();
            let merged = SecretRequest::new(reads, request.place().cloned());
            self.reads.insert(app.clone(), merged);
        }
        for asked in &other.secrets {
            if let Some(mine) = self.secrets.iter_mut().find(|mine| mine.same_read(asked)) {
                mine.required |= asked.required;
                continue;
            }
            // The secrets of one unit or task stand together.
            let last = self
                .secrets
                .iter()
                .rposition(|mine| mine.consumer == asked.consumer);
            let at = last.map_or(self.secrets.len(), |last| last.saturating_add(1));
            self.secrets.insert(at, asked.clone());
        }
        true
    }
}
