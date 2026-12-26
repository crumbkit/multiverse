//! The expiry of archives: `mxv clean --expire`, which deletes each finished
//! archive older than the config file's `retain` for good, after one question.
//! It runs no other pass, and no other command deletes an archive by its age.
//!
//! [`Expiry`] decides which archives expire, for the run, for the line that
//! `mxv clean --all` prints and for the column `EXPIRES` of `mxv list
//! --archived`. An archive stays when it holds work that is found nowhere
//! else, when something else uses its data, and when a read fails, and its row
//! says why. The library checks all of it again under the archive's lock
//! before it deletes anything.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crumbkit::{Batch, Run, Yes};
use multiverse::{
    Archive, ArchiveDeleted, ArchiveState, Archives, Expired, ExpiryRecords, Git, Lifecycle, Runs,
    VolumesAsked, Workspaces,
};

use super::archiving::Tally;
use super::row::{CleanRow, CleanState};
use crate::archive::{ArchiveFailure, archives};
use crate::caller::Caller;
use crate::clock;
use crate::config::Retain;
use crate::environment::Environment;
use crate::failures::MxvFailure;
use crate::rows::Expires;
use crate::units::Size;
use crate::verbs::configured;

mod plan;
#[cfg(test)]
mod tests;
mod words;

use plan::Planned;
pub(crate) use words::WITH_EACH;

/// The age from which an archive expires when the config file sets no
/// `retain`: 30 days.
const DEFAULT_RETAIN: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// Returns the `retain` of the config file's `setting`, or `None` when it
/// turns the expiry off.
const fn retain(setting: Option<Retain>) -> Option<Duration> {
    match setting {
        None => Some(DEFAULT_RETAIN),
        Some(Retain::Off) => None,
        Some(Retain::After(after)) => Some(after),
    }
}

/// Returns how old `archive` is at `now`, or `None` when its time lies ahead
/// of the clock.
fn age(archive: &Archive, now: SystemTime) -> Option<Duration> {
    let now = now.duration_since(UNIX_EPOCH).ok()?.as_secs();
    now.checked_sub(archive.time).map(Duration::from_secs)
}

/// Returns the age of `archive` when it is older than `retain` at `now`. An
/// archive that is exactly that old, or whose time lies ahead of the clock,
/// is not.
fn expired_age(archive: &Archive, retain: Duration, now: SystemTime) -> Option<Duration> {
    age(archive, now).filter(|age| *age > retain)
}

/// An archive that has expired.
struct Due {
    /// The archive, as the plan read it.
    archive: Archive,
    /// How old it is.
    age: Duration,
    /// Its docker volumes, which go with it.
    volumes: Vec<String>,
    /// The directory of its service data, or `None` when it has none.
    services: Option<PathBuf>,
    /// The bytes that its files and its service data take.
    bytes: u64,
}

impl Due {
    /// Returns the row of the archive in `state`, which frees `bytes`.
    fn row(&self, state: CleanState, retain: Duration, bytes: u64) -> CleanRow {
        let mut row = CleanRow::of_archive(
            self.archive.name.to_string(),
            state,
            words::expired(self.age, retain),
        );
        row.freed = Size(bytes);
        row.volumes.clone_from(&self.volumes);
        row.services = shown(self.services.as_deref());
        row.ignored = words::ignored(&self.archive);
        row
    }
}

/// Returns the directory `services` of service data as a row's JSON shows it.
fn shown(services: Option<&Path>) -> Option<String> {
    services.map(|path| path.display().to_string())
}

/// The records and the directories that the expiry reads.
pub(crate) struct Expiry {
    /// The workspaces.
    workspaces: Workspaces<Git>,
    /// The archives.
    archives: Archives,
    /// The run files, docker volumes, service data and locks.
    runs: Runs,
    /// The records, read once.
    records: ExpiryRecords,
    /// The age from which an archive expires, or `None` for never.
    retain: Option<Duration>,
    /// The time at which the archives are measured.
    now: SystemTime,
}

impl Expiry {
    /// Reads every record and the config file.
    ///
    /// # Errors
    ///
    /// Returns the failure of the config file and of a directory of records
    /// that cannot be read.
    pub(crate) fn read(environment: &Environment) -> Result<Self, MxvFailure> {
        let retain = retain(environment.config()?.retain);
        let workspaces = configured(environment)?;
        let archives = archives(environment)?;
        let runs = environment.runs()?;
        let records = Lifecycle::new(&workspaces, &archives, &runs).expiry_records()?;
        Ok(Self {
            workspaces,
            archives,
            runs,
            records,
            retain,
            now: clock::wall_now(),
        })
    }

    /// Returns the commands that delete an archive. The record holds the last
    /// copy of the workspace's stable id, so its Keychain items go with it.
    fn lifecycle(&self) -> Lifecycle<'_, Git> {
        Lifecycle::new(&self.workspaces, &self.archives, &self.runs)
            .with_forget(multiverse::forget_keychain)
    }

    /// Returns when `archive`, a finished one, expires, or why it never does.
    pub(crate) fn expires(&self, archive: &Archive) -> Expires {
        let Some(retain) = self.retain else {
            return Expires::never(words::NEVER_OFF.to_owned());
        };
        match self.lifecycle().unexpired(&self.records, archive) {
            Ok(None) => Expires::at(archive.time.saturating_add(retain.as_secs())),
            Ok(Some(why)) => Expires::never(words::never(&why)),
            Err(_) => Expires::never(words::NEVER_UNCHECKED.to_owned()),
        }
    }

    /// Returns the reason that keeps `archive` whatever its age, or `None`
    /// when nothing does.
    fn keeps(&self, archive: &Archive) -> Option<String> {
        match self.lifecycle().unexpired(&self.records, archive) {
            Ok(why) => why.map(|why| words::unexpired(archive.name.as_str(), &why)),
            Err(error) => Some(words::unchecked(&MxvFailure::from(error).to_string())),
        }
    }

    /// Returns the number of archives that `mxv clean --expire` would delete.
    fn due(&self, retain: Duration) -> usize {
        self.finished()
            .filter(|archive| expired_age(archive, retain, self.now).is_some())
            .filter(|archive| self.keeps(archive).is_none())
            .count()
    }

    /// Returns each finished archive.
    fn finished(&self) -> impl Iterator<Item = &Archive> {
        let archives = self.records.archives.archives.iter();
        archives.filter(|archive| archive.state == ArchiveState::Archived)
    }

    /// Deletes the archive of `due`, which the question named, and returns its
    /// row, or a kept row when a check under its lock found a reason to keep
    /// it.
    fn delete(&self, due: &Due, retain: Duration) -> Result<CleanRow, crumbkit::Error> {
        let asked = VolumesAsked::new(due.volumes.clone());
        let ended = self
            .lifecycle()
            .expire_archive(&due.archive, &asked)
            .map_err(MxvFailure::from)?;
        let name = due.archive.name.to_string();
        match ended {
            Expired::Ended(ArchiveDeleted::Done(removed)) => {
                let mut row = due.row(CleanState::Deleted, retain, due.bytes);
                row.warnings = crate::rows::joined(&removed.warnings);
                row.services = shown(removed.services.as_deref());
                row.secrets = removed.secrets;
                Ok(row)
            }
            // A restore, another run or a move to a dated name took the
            // record after the plan.
            Expired::Ended(ArchiveDeleted::Unchanged) => Ok(CleanRow::of_archive(
                name,
                CleanState::Kept,
                words::kept(due.age, words::GONE),
            )),
            Expired::Kept(why) => Ok(CleanRow::of_archive(
                name.clone(),
                CleanState::Kept,
                words::kept(due.age, &words::unexpired(&name, &why)),
            )),
            Expired::Ended(
                ArchiveDeleted::Changed
                | ArchiveDeleted::HalfMoved(_)
                | ArchiveDeleted::VolumesInUse(_),
            ) => Err(ArchiveFailure::ExpiryChanged { name }.into()),
        }
    }
}

/// Runs `mxv clean --expire`: it asks one question that names every archive
/// that has expired with what goes with it, and deletes them, or reports them
/// on a dry run. With `names` it considers only the archives of those names,
/// and gives each one a row or a failure. An archive whose deletion fails
/// stays or keeps its record, and the run goes on with the others.
pub(super) fn run(
    output: &mut Run,
    environment: &Environment,
    names: &[String],
    yes: Yes,
    caller: &Caller,
) -> Result<Batch<CleanRow, crumbkit::Error>, crumbkit::Error> {
    let expiry = Expiry::read(environment)?;
    let none: [String; 0] = [];
    if expiry.retain.is_none() && names.is_empty() {
        return Ok(Batch::new(&["clean"], "names", &none).note(words::OFF));
    }
    let mut planned = expiry.plan(environment, names);
    // Without a `retain` the plan deletes nothing, so no text names it.
    let retain = expiry.retain.unwrap_or_default();
    if planned.is_empty() {
        return Ok(Batch::new(&["clean"], "names", &none).note(words::nothing(retain)));
    }
    // The deletions come first, then the kept archives and the failures.
    planned.sort_by_key(|one| !matches!(one, Planned::Delete(_)));
    let due: Vec<&Due> = planned
        .iter()
        .filter_map(|one| match one {
            Planned::Delete(due) => Some(&**due),
            Planned::Keep(..) | Planned::Fail(..) => None,
        })
        .collect();
    let dry = output.is_dry_run();
    // A person who answered the question has read what goes with each one.
    let mut note = Vec::new();
    if !due.is_empty() && (dry || yes != Yes::default()) {
        note = words::details(&due, retain);
        note.push(words::with_each());
    }
    if !dry && !due.is_empty() {
        crate::question::confirm(output, yes, &words::question(&due, retain))?;
    }
    let keys: Vec<String> = planned
        .iter()
        .map(|one| match one {
            Planned::Delete(due) => due.archive.name.to_string(),
            Planned::Keep(name, _) | Planned::Fail(name, _) => name.clone(),
        })
        .collect();
    let mut batch = Batch::new(&["clean"], "names", &keys);
    let mut tally = Tally::default();
    let mut secrets = 0;
    for one in planned {
        let result = match one {
            Planned::Delete(due) if dry => Ok(due.row(CleanState::WouldDelete, retain, due.bytes)),
            Planned::Delete(due) => expiry.delete(&due, retain),
            Planned::Keep(name, reason) => Ok(CleanRow::of_archive(name, CleanState::Kept, reason)),
            Planned::Fail(_, error) => Err(error),
        };
        if let Ok(row) = &result {
            tally.count(row);
            secrets += row.secrets;
        }
        batch.push(caller.told(result));
    }
    if secrets > 0 {
        note.push(words::secrets(secrets));
    }
    note.push(tally.summary(0, &[], dry));
    Ok(batch.note(crate::question::lines(&note.join("\n"))))
}

/// Returns the note of `mxv list --archived` when `failure` keeps [`Expiry`]
/// from reading what decides when an archive expires.
pub(crate) fn unknown(failure: &MxvFailure) -> String {
    words::unknown(&failure.to_string())
}

/// Returns the line of `mxv clean --all` about the archives that `mxv clean
/// --expire` would delete, or `None` when it would delete none or the records
/// cannot be read. The clean itself deletes none of them.
pub(super) fn due_line(environment: &Environment) -> Option<String> {
    let expiry = Expiry::read(environment).ok()?;
    let retain = expiry.retain?;
    let count = expiry.due(retain);
    (count > 0).then(|| words::due(count, retain))
}
