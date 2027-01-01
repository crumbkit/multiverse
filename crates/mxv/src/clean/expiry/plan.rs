//! What the expiry does with each archive, decided before the question: with
//! every archive that is older than `retain`, or with those that the caller
//! named. A name selects an archive and is no way round a check.

use std::time::Duration;

use multiverse::health::{self, Problem};
use multiverse::{Archive, ArchiveState, Git};

use super::{Due, Expiry, age, expired_age, words};
use crate::archive::{ArchiveFailure, Deletion};
use crate::environment::Environment;
use crate::rows::text_of_problem;
use crate::verbs::parse_name;

/// What the expiry does with one archive that is older than `retain` or that
/// the caller named, or with a record that it cannot read.
pub(super) enum Planned {
    /// It deletes the archive.
    Delete(Box<Due>),
    /// It keeps the record of this name, for this reason.
    Keep(String, String),
    /// It keeps what has this name, because it could not read what the archive
    /// would take with it, or no archive has the name.
    Fail(String, crumbkit::Error),
}

/// A record that is no finished archive, which `mxv repair` and `mxv archive`
/// own.
struct Unfinished<'a> {
    /// The name of the record.
    name: String,
    /// The archive, which stopped partway, or `None` when mxv cannot read the
    /// record.
    archive: Option<&'a Archive>,
    /// Why it stays.
    why: String,
}

impl Expiry {
    /// Decides about every archive that is older than `retain`, or with
    /// `names` about each archive that has one of them, and changes nothing.
    /// A name that stands twice in `names` counts once.
    pub(super) fn plan(&self, environment: &Environment, names: &[String]) -> Vec<Planned> {
        let unfinished = self.unfinished();
        if !names.is_empty() {
            return names
                .iter()
                .enumerate()
                .filter(|(at, name)| !names.iter().take(*at).any(|earlier| earlier == *name))
                .map(|(_, name)| self.named(environment, name, &unfinished))
                .collect();
        }
        let Some(retain) = self.retain else {
            return Vec::new();
        };
        let mut planned: Vec<Planned> = self
            .finished()
            .filter_map(|archive| {
                let age = expired_age(archive, retain, self.now)?;
                Some(self.decide(environment, archive, age))
            })
            .collect();
        planned.extend(unfinished.into_iter().filter_map(|record| {
            let why = match record.archive {
                Some(archive) => words::kept(expired_age(archive, retain, self.now)?, &record.why),
                None => record.why,
            };
            Some(Planned::Keep(record.name, why))
        }));
        planned
    }

    /// Decides about the archive that the caller called `name`.
    fn named(
        &self,
        environment: &Environment,
        name: &str,
        unfinished: &[Unfinished<'_>],
    ) -> Planned {
        let keep = |why| Planned::Keep(name.to_owned(), why);
        if let Some(record) = unfinished.iter().find(|record| record.name == name) {
            let age = record.archive.and_then(|archive| age(archive, self.now));
            return keep(
                age.map_or_else(|| record.why.clone(), |age| words::kept(age, &record.why)),
            );
        }
        let Some(archive) = self
            .finished()
            .find(|archive| archive.name.as_str() == name)
        else {
            let error = match parse_name(name) {
                Ok(_) => ArchiveFailure::RestoreNotFound {
                    name: name.to_owned(),
                }
                .into(),
                Err(bad) => bad.into(),
            };
            return Planned::Fail(name.to_owned(), error);
        };
        let Some(age) = age(archive, self.now) else {
            return keep(words::AHEAD.to_owned());
        };
        match self.retain {
            None => keep(words::off(age)),
            Some(retain) if expired_age(archive, retain, self.now).is_none() => {
                keep(words::young(age, retain))
            }
            Some(_) => self.decide(environment, archive, age),
        }
    }

    /// Decides about `archive`, a finished one that is `age` old, which is
    /// longer than `retain`.
    fn decide(&self, environment: &Environment, archive: &Archive, age: Duration) -> Planned {
        let name = archive.name.to_string();
        if let Some(why) = self.keeps(archive) {
            return Planned::Keep(name, words::kept(age, &why));
        }
        let lifecycle = self.lifecycle();
        // Only a stopped restore leaves something else to delete, and an
        // archive with one stays.
        let deletion = Deletion::plan(environment, &lifecycle, archive);
        match deletion {
            Ok(deletion) => Planned::Delete(Box::new(Due {
                archive: archive.clone(),
                age,
                services: deletion.services,
                bytes: lifecycle.archive_bytes(archive),
            })),
            Err(error) => Planned::Fail(name, error),
        }
    }

    /// Returns each record that is no finished archive: one that cannot be
    /// read, and one whose archive stopped partway (legacy `Retiring`/`Retired`).
    fn unfinished(&self) -> Vec<Unfinished<'_>> {
        let records = &self.records;
        let broken = health::classify(&Git, &records.workspaces, &records.archives).archives;
        let mut found: Vec<Unfinished<'_>> = broken
            .into_iter()
            .filter_map(|broken| {
                let why = words::broken(&text_of_problem(&broken.problem, &broken.name));
                let archive = if matches!(broken.problem, Problem::Unreadable { .. }) {
                    None
                } else {
                    Some(records.archives.archives.iter().find(|archive| {
                        archive.name.as_str() == broken.name
                            && archive.state != ArchiveState::Archived
                    })?)
                };
                Some(Unfinished {
                    name: broken.name,
                    archive,
                    why,
                })
            })
            .collect();
        for archive in &records.archives.archives {
            if archive.state != ArchiveState::Archived
                && !found.iter().any(|item| item.name == archive.name.as_str())
            {
                found.push(Unfinished {
                    name: archive.name.to_string(),
                    archive: Some(archive),
                    why: words::broken("the archive stopped before it finished"),
                });
            }
        }
        found
    }
}
