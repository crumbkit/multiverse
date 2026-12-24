//! The listing of `mxv list --archived`.

use crumbkit::{Call, Listing, Recovery};
use multiverse::health;
use multiverse::{ArchiveRecords, Git};

use super::{archives, broken_row, row};
use crate::cli::ListArgs;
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
    let mut rows: Vec<WorkspaceRow> = broken
        .iter()
        .map(|broken| broken_row(broken, &records.archives))
        .collect();
    rows.extend(
        records
            .archives
            .iter()
            .filter(|archive| {
                !broken
                    .iter()
                    .any(|found| found.name == archive.name.as_str())
            })
            .map(row),
    );
    let shown = args.page.limit().unwrap_or(usize::MAX).min(rows.len());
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
    let listing = args.page.first_of(rows).described("archives");
    Ok(next::with(listing, steps))
}
