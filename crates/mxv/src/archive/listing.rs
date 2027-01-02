//! The listing of `mxv list --archived`, and the row of an archive.

use std::time::{Duration, UNIX_EPOCH};

use crumbkit::{Call, Listing, Recovery};
use multiverse::health::{self, Broken, Problem};
use multiverse::{Archive, ArchiveRecords, ArchiveState, Git};

use super::archives;
use crate::cli::ListArgs;
use crate::clock;
use crate::environment::Environment;
use crate::failures::MxvFailure;
use crate::next::{self, Next};
use crate::rows::WorkspaceRow;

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
    let has_restorable = found
        .iter()
        .take(shown)
        .any(|(archive, _)| archive.is_some_and(|a| a.state == ArchiveState::Archived));
    let rows: Vec<WorkspaceRow> = found.into_iter().map(|(_, row)| row).collect();
    let mut steps: Vec<Next> = broken
        .iter()
        .take(shown)
        .flat_map(|broken| next::of_broken(broken, &records.archives))
        .collect();
    if has_restorable {
        steps.push(Next::new(
            "Rebuild an archived workspace that has no problem in its row",
            Recovery::Run(Call::new(&["restore"]).arg("name")),
        ));
    }
    let listing = args.page.first_of(rows).described("archives");
    Ok(next::with(listing, steps))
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
    WorkspaceRow::from(&archive.workspace()).archived(age(archive), local)
}

/// Returns the archive of `found` that `broken` names, or `None` for a record
/// that mxv cannot read.
fn archive_of<'a>(broken: &Broken, found: &'a [Archive]) -> Option<&'a Archive> {
    match broken.problem {
        Problem::Unreadable { .. } => None,
        Problem::CheckoutsGone | Problem::CreateUnfinished => found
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
