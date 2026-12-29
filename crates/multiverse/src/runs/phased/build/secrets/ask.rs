//! The secrets of one repository that a person is asked to grant.

use std::collections::BTreeMap;

use phase::{AppName, SecretRequest};

use crate::error::Error;
use crate::phase_plan::secrets::{AskedSecret, Consumer, UnitSecrets};
use crate::runs::GrantRepository;
use crate::runs::phased::grants::Holding;

/// What [`Runs::secret_granting`] and [`Runs::task_secret_granting`] found: what
/// a person is asked, and the repositories that they could not compare.
///
/// [`Runs::secret_granting`]: crate::Runs::secret_granting
/// [`Runs::task_secret_granting`]: crate::Runs::task_secret_granting
#[derive(Debug, Default)]
#[non_exhaustive]
pub struct SecretAsks {
    /// The secrets that no person granted.
    pub asks: Vec<SecretAsk>,
    /// Each repository whose secret grant file cannot be read, once, with the
    /// failure. None of its secrets counts as granted, and `asks` holds none of
    /// them.
    pub unread: Vec<(GrantRepository, Error)>,
}

impl SecretAsks {
    /// Adds what `other` found, such as that of the tasks beside the units. An ask
    /// of a repository that has one stands beside it.
    pub fn add(&mut self, other: Self) {
        self.asks.extend(other.asks);
        for (repository, error) in other.unread {
            self.add_unread(repository, error);
        }
    }

    /// Adds the failure to read the secret grant file of `repository`, once.
    pub(in crate::runs::phased) fn add_unread(
        &mut self,
        repository: GrantRepository,
        error: Error,
    ) {
        let mut known = self.unread.iter();
        if !known.any(|(known, _)| known.same_grant(&repository)) {
            self.unread.push((repository, error));
        }
    }
}

/// The secrets that the host units or a task of a repository read and that no
/// person has granted, which [`Runs::secret_granting`] and
/// [`Runs::task_secret_granting`] return. Only [`Runs::grant_secrets`] adds them
/// to the repository's secret grant.
///
/// [`Runs::secret_granting`]: crate::Runs::secret_granting
/// [`Runs::task_secret_granting`]: crate::Runs::task_secret_granting
/// [`Runs::grant_secrets`]: crate::Runs::grant_secrets
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SecretAsk {
    /// The repository, whose grant the units and tasks share.
    repository: GrantRepository,
    /// The reads that a yes grants, by the name of the entry.
    pub(super) reads: BTreeMap<AppName, SecretRequest>,
    /// Each secret, for the question, in the units' start order. A unit has the
    /// name that the repository gives it.
    secrets: Vec<AskedSecret>,
}

impl SecretAsk {
    /// Returns the ask of `missing`, the reads of `unit` that no person granted
    /// in the repository of `holding`.
    pub(in crate::runs::phased) fn of(
        holding: Holding,
        unit: &UnitSecrets,
        missing: SecretRequest,
    ) -> Self {
        let mut secrets = unit.asked(&missing);
        for asked in &mut secrets {
            if let Consumer::Unit(name) = &mut asked.consumer {
                *name = holding.entry.to_string();
            }
        }
        Self {
            repository: holding.repository,
            reads: BTreeMap::from([(holding.entry, missing)]),
            secrets,
        }
    }

    /// Adds `self` to the ask of the same repository in `asks`, or beside them.
    pub(super) fn add_to(self, asks: &mut Vec<Self>) {
        if !asks.iter_mut().any(|mine| mine.merge(&self)) {
            asks.push(self);
        }
    }

    /// Returns the repository whose secret grant a yes widens.
    #[must_use]
    pub const fn grant_repository(&self) -> &GrantRepository {
        &self.repository
    }

    /// Returns each secret that the question names: the unit or task, the
    /// variable, the store, the reference and the file that names it.
    #[must_use]
    pub fn secrets(&self) -> &[AskedSecret] {
        &self.secrets
    }

    /// Adds each read of `other` that this ask lacks when `other` is the ask
    /// of the same repository, such as that of another workspace that contains
    /// it, and reports whether it did. A secret that either of the two requires
    /// is required. The ask of another repository changes nothing.
    pub fn merge(&mut self, other: &Self) -> bool {
        if !self.repository.same_grant(&other.repository) {
            return false;
        }
        for (entry, request) in &other.reads {
            let mine = self.reads.get(entry).map_or(&[][..], SecretRequest::reads);
            let added = request.reads().iter().filter(|read| !mine.contains(read));
            let reads: Vec<_> = mine.iter().chain(added).cloned().collect();
            self.reads.insert(entry.clone(), SecretRequest::from(reads));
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
                .rposition(|mine| mine.consumer.same_entry(&asked.consumer));
            let at = last.map_or(self.secrets.len(), |last| last.saturating_add(1));
            self.secrets.insert(at, asked.clone());
        }
        true
    }
}
