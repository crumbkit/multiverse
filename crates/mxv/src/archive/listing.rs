//! The listing of `mxv list --archived`, and the row of an archive.

use std::time::{Duration, UNIX_EPOCH};

use crumbkit::{Call, Listing, Recovery};
use multiverse::health::{self, Broken, Problem};
use multiverse::{Archive, ArchiveRecords, ArchiveState, Git};

use super::archives;
use crate::clean::{Expiry, unknown};
use crate::cli::ListArgs;
use crate::clock;
use crate::environment::Environment;
use crate::failures::MxvFailure;
use crate::next::{self, Next};
use crate::rows::{Expires, WorkspaceRow};
use crate::together::together;

#[cfg(test)]
mod tests;

/// How many archives one listing asks git about at the same time. Each one
/// runs one git command at a time, so this is also the most git commands at
/// once. The other archives wait until one of these is answered.
const MOST_AT_ONCE: usize = 8;

/// Returns each archive as a row, the broken ones first with their repair. The
/// next steps are those of each broken row on the page, and then the restore
/// of an archive when the page holds one that nothing is wrong with.
pub(crate) fn list(
    environment: &Environment,
    args: &ListArgs,
) -> Result<Listing<WorkspaceRow>, MxvFailure> {
    let records: ArchiveRecords = archives(environment)?.list()?;
    let live = multiverse::Store::new(environment.records()?).list()?;
    let broken = health::classify(&Git, &live, &records).archives;
    let mut found: Vec<(Option<&Archive>, WorkspaceRow)> = broken
        .iter()
        .map(|broken| {
            let archive = archive_of(broken, &records.archives);
            (archive, broken_row(broken, archive))
        })
        .collect();
    found.extend(
        records
            .archives
            .iter()
            .filter(|archive| {
                !broken
                    .iter()
                    .any(|found| found.name == archive.name.as_str())
            })
            .map(|archive| (Some(archive), row(archive))),
    );
    let shown = args.page.limit().unwrap_or(usize::MAX).min(found.len());
    // Each answer asks git what origin holds, so only the page gets one.
    // The archives do not depend on what decides their expiry, such as the
    // config file, so a failure there leaves them listed.
    let expiry = Expiry::read(environment);
    let rows = match &expiry {
        Ok(expiry) => expiring(found, shown, |archive| expiry.expires(archive)),
        Err(_) => found.into_iter().map(|(_, row)| row).collect(),
    };
    let mut steps: Vec<Next> = broken
        .iter()
        .take(shown)
        .flat_map(|broken| next::of_broken(broken, &records.archives))
        .collect();
    if shown > broken.len() {
        steps.push(Next::new(
            "Rebuild an archived workspace that has no problem in its row",
            Recovery::Run(Call::new(&["restore"]).arg("name")),
        ));
    }
    let mut listing = args.page.first_of(rows).described("archives");
    if let Err(failure) = &expiry {
        listing = listing.note(crate::question::lines(&unknown(failure)));
    }
    Ok(next::with(listing, steps))
}

/// Returns the rows of `found` in their order. Each of the first `shown` that
/// belongs to a finished archive also says when it expires, as `expires`
/// answers.
fn expiring(
    found: Vec<(Option<&Archive>, WorkspaceRow)>,
    shown: usize,
    expires: impl Fn(&Archive) -> Expires + Sync,
) -> Vec<WorkspaceRow> {
    let found = found.into_iter().enumerate().collect();
    together(
        found,
        MOST_AT_ONCE,
        |(place, (archive, row))| match archive {
            Some(archive) if place < shown && archive.state == ArchiveState::Archived => {
                row.expiring(expires(archive))
            }
            _ => row,
        },
    )
}

/// Returns the age of `archive`.
fn age(archive: &Archive) -> crumbkit::Age {
    let now = clock::wall_now();
    crumbkit::Age::since(UNIX_EPOCH + Duration::from_secs(archive.time), now)
}

/// Returns the row of `archive`.
pub(crate) fn row(archive: &Archive) -> WorkspaceRow {
    let local = archive
        .checkouts
        .iter()
        .map(|checkout| checkout.local_only.len())
        .sum();
    WorkspaceRow::from(&archive.workspace()).archived(age(archive), local, &archive.ignored)
}

/// Returns the archive of `found` that `broken` names, or `None` for a record
/// that mxv cannot read.
fn archive_of<'a>(broken: &Broken, found: &'a [Archive]) -> Option<&'a Archive> {
    match broken.problem {
        Problem::Unreadable { .. } => None,
        Problem::ArchiveUnfinished
        | Problem::ArchiveNotStarted
        | Problem::ArchiveWorkspaceRemoved
        | Problem::ArchivePinsGone
        | Problem::ArchiveBesideNewerWorkspace
        | Problem::RenameUnfinished
        | Problem::RestoreUnfinished
        | Problem::RestoreStopped
        | Problem::CheckoutsGone
        | Problem::CreateUnfinished => found
            .iter()
            .find(|archive| archive.name.as_str() == broken.name),
    }
}

/// Returns the row of `broken` in a listing of the archives: the row of
/// `archive`, the one of its name, with its problem, or the name alone for a
/// record that mxv cannot read.
fn broken_row(broken: &Broken, archive: Option<&Archive>) -> WorkspaceRow {
    archive.map_or_else(
        || WorkspaceRow::broken(broken),
        |archive| row(archive).with_broken(broken),
    )
}
