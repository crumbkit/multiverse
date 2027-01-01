//! `mxv list` and `mxv show`, which print the workspaces and change nothing
//! but the time that `mxv show` records for each workspace that it names.

use std::collections::{HashMap, HashSet};
use std::process::ExitCode;

use crumbkit::{Batch, Call, Page, Recovery, Run};
use multiverse::health::{self, Problem};
use multiverse::{Git, ManifestProblem, Workspace};

use super::{LIST, configured, parse_name, store};
use crate::cli::{ListArgs, ShowArgs};
use crate::environment::Environment;
use crate::failures::MxvFailure;
use crate::next::{self, Next};
use crate::processes;
use crate::rows::{ShowRow, WorkspaceRow};

mod screen;

pub(crate) use screen::default_rows;

/// The workspaces, before `mxv list` prints a page of them.
struct Listed {
    /// Which rows the caller asked for.
    page: Page<25, 100>,
    /// A row for each workspace, the broken ones first.
    rows: Vec<WorkspaceRow>,
    /// How many of the rows the page holds.
    shown: usize,
    /// The steps of the problems on the page, or of an empty list.
    steps: Vec<Next>,
    /// The step that shows workspaces, when the page holds one without a
    /// problem.
    show: Option<Next>,
}

/// Runs `mxv list` and prints its result. `default` is the most rows of the
/// default text, which says once what is the same for every workspace, or
/// `None` when the caller chose another view.
pub(crate) fn finish_list(
    output: Run,
    environment: &Environment,
    args: &ListArgs,
    default: Option<usize>,
) -> ExitCode {
    if args.archived {
        return crumbkit::finish(output, LIST, crate::archive::list(environment, args));
    }
    let listed = list(environment, args);
    if let Some(most) = default {
        let text = listed.map(|listed| screen::screen(listed, most));
        return crumbkit::finish(output, screen::SCREEN, text);
    }
    let listing = listed.map(|mut listed| {
        listed.steps.extend(listed.show);
        let listing = listed.page.first_of(listed.rows);
        next::with(listing.described("workspaces"), listed.steps)
    });
    crumbkit::finish(output, LIST, listing)
}

/// Returns the workspaces: a row for each broken record
/// with its repair first, such as a record that mxv cannot read or an
/// archive that has not finished, and then the other workspaces in name
/// order. With `--sizes`, each workspace's row on the page holds its
/// sizes, and only the workspaces on the page are measured.
fn list(environment: &Environment, args: &ListArgs) -> Result<Listed, MxvFailure> {
    let records = store(environment)?.list()?;
    let archived = crate::archive::archives(environment)?.list()?;
    let broken = health::classify(&Git, &records, &archived).workspaces;
    let measure = if args.sizes {
        Some(configured(environment)?)
    } else {
        None
    };
    let shown = args.page.limit().unwrap_or(usize::MAX);
    let live: HashMap<&str, &Workspace> = records
        .workspaces
        .iter()
        .map(|workspace| (workspace.name.as_str(), workspace))
        .collect();
    let archived_by_name: HashMap<&str, _> = if broken.is_empty() {
        HashMap::new()
    } else {
        archived
            .archives
            .iter()
            .map(|archive| (archive.name.as_str(), archive))
            .collect()
    };
    let broken_names: HashSet<&str> = broken.iter().map(|found| found.name.as_str()).collect();
    let mut listed: Vec<(Option<&Workspace>, WorkspaceRow)> = broken
        .iter()
        .map(|broken| {
            if matches!(broken.problem, Problem::Unreadable { .. }) {
                return (None, WorkspaceRow::broken(broken));
            }
            if let Some(&workspace) = live.get(broken.name.as_str()) {
                return (
                    Some(workspace),
                    WorkspaceRow::from(workspace).with_broken(broken),
                );
            }
            let row = archived_by_name.get(broken.name.as_str()).map_or_else(
                || WorkspaceRow::broken(broken),
                |archive| crate::archive::row(archive).with_broken(broken),
            );
            (None, row)
        })
        .collect();
    listed.extend(
        records
            .workspaces
            .iter()
            .filter(|workspace| !broken_names.contains(workspace.name.as_str()))
            .map(|workspace| (Some(workspace), WorkspaceRow::from(workspace))),
    );
    let shown = shown.min(listed.len());
    let mut steps: Vec<Next> = broken
        .iter()
        .take(shown)
        .flat_map(|broken| next::of_broken(broken, &archived.archives))
        .collect();
    if listed.is_empty() {
        steps.push(next::of_empty());
    }
    let show = (shown > broken.len()).then(|| {
        Next::new(
            "Show up to 100 workspaces by name in one call",
            Recovery::Run(Call::new(&["show"]).arg("names")),
        )
    });
    let rows = listed
        .into_iter()
        .enumerate()
        .map(|(index, (workspace, row))| match (&measure, workspace) {
            // A workspace that mxv cannot measure keeps its row with the
            // failure as its problem, unless it already has one, and the
            // others are still measured.
            (Some(workspaces), Some(workspace)) if index < shown => {
                match workspaces.disk_usage(workspace) {
                    Ok(usage) => row.with_usage(&usage),
                    Err(_) if row.has_problem() => row,
                    Err(error) => row.with_problem(format!("mxv cannot measure it: {error}")),
                }
            }
            _ => row,
        })
        .collect();
    Ok(Listed {
        page: args.page.clone(),
        rows,
        shown,
        steps,
        show,
    })
}

/// Returns the workspaces that `args` names, in the order given, with a
/// failure for each name that no workspace has.
pub(crate) fn show(
    environment: &Environment,
    args: &ShowArgs,
) -> Result<Batch<ShowRow, MxvFailure>, MxvFailure> {
    let workspaces = configured(environment)?;
    let root = environment.root()?;
    let mut batch = Batch::new(&["show"], "names", &args.names);
    for text in &args.names {
        let found = parse_name(text).and_then(|name| {
            let workspace = workspaces.find(&name)?.ok_or(MxvFailure::NotFound {
                name: name.to_string(),
            })?;
            processes::touch_named(environment, &workspace.name);
            let row = if args.sizes {
                let usage = workspaces.disk_usage(&workspace)?;
                ShowRow::new(&workspace, &root).with_usage(&usage)
            } else {
                ShowRow::new(&workspace, &root)
            };
            // When `--sizes` is given, disk usage already warns about a
            // manifest file that cannot be read, so only a manifest that
            // parses adds its own warnings. Two files of a merged manifest
            // whose names clash each parse, so the disk usage cannot see the
            // clash, and the merge's error is added here.
            let (row, warnings) = match workspace.manifest() {
                Ok(Some(manifest)) => {
                    let warnings = manifest.warnings.clone();
                    (row.with_services(&workspace, &manifest), warnings)
                }
                Ok(None) => (row, Vec::new()),
                Err(error)
                    if matches!(error.problem, ManifestProblem::NameClash { .. })
                        || (workspace.has_several_checkouts()
                            && matches!(error.problem, ManifestProblem::ServiceClash { .. })) =>
                {
                    let warning = format!(
                        "the merged manifest cannot be used, and `mxv up` fails with mxv::manifest::name_clash: {error}"
                    );
                    (row, vec![warning])
                }
                Err(error) if !args.sizes => (row, vec![error.to_string()]),
                Err(_) => (row, Vec::new()),
            };
            Ok(row.with_warnings(&warnings))
        });
        batch.push(found);
    }
    Ok(batch)
}
