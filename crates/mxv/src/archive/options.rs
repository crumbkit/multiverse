//! What each caller lets an archive delete, and how an archive with `--yes`
//! differs from the one that a dry run without it reports.

use std::fmt;

use multiverse::{
    ARCHIVE_MAX_FILE, ArchiveOptions, ArchivePlan, ArchivePlanned, Archives, DeclaredPaths,
    DisposableSet, Git, Mode, TestOutput, WorkspaceName, Workspaces, in_quotes,
};
use schemars::JsonSchema;
use serde::Serialize;

use super::ArchiveArgs;
use super::failure::Asked;
use super::result::DisposableRow;
use crate::environment::Environment;
use crate::failures::MxvFailure;
use crate::units::Size;

/// Returns the options of an archive of the workspace `name` with `args`,
/// from the config file's `archive_max_file` and whether a container of the
/// workspace ran.
///
/// The question of `mxv archive` names each path that only a repository's
/// `mxv.toml` declares disposable, so a yes deletes those and no
/// browser-test output for its name. An archive that asks nothing has the same
/// options. The only paths that it deletes because `mxv.toml` alone declares
/// them are browser-test output, which its result names, and it keeps
/// browser-test output that no `mxv.toml` declares. With `--yes` and in a sweep,
/// where no question names the paths, the archive keeps them, or loses them
/// with `--force`, and deletes browser-test output, which `mxv reclaim` alone
/// keeps.
pub(crate) fn options(
    environment: &Environment,
    name: &WorkspaceName,
    args: &ArchiveArgs,
) -> Result<ArchiveOptions, crumbkit::Error> {
    let max_file = environment
        .config()?
        .archive_max_file
        .unwrap_or(ARCHIVE_MAX_FILE);
    let ran = environment.runs()?.containers_ran(name);
    let options = ArchiveOptions::new(args.force, ran).with_max_file(max_file);
    Ok(if args.answered() {
        unasked(options, args.keeps_test_output)
    } else {
        options
    })
}

/// Returns `options` for an archive whose question no person reads.
const fn unasked(options: ArchiveOptions, keeps_test_output: bool) -> ArchiveOptions {
    let options = options.with_test_output(if keeps_test_output {
        TestOutput::AsDeclared
    } else {
        TestOutput::Delete
    });
    options.with_declared(if options.force {
        DeclaredPaths::Delete
    } else {
        DeclaredPaths::Keep
    })
}

/// What an archive with `--yes` would do that the archive of the question
/// would not.
#[derive(Debug, Default, PartialEq, Eq, Serialize, JsonSchema)]
pub(crate) struct WithYes {
    /// The directories of browser-test output that `--yes` deletes and the
    /// question keeps.
    pub(super) deletes: Vec<DisposableRow>,
    /// The directories that `--yes` keeps in the archive and a yes at the
    /// question deletes, relative to the workspace's directory, such as
    /// `app/data/`.
    pub(super) keeps: Vec<String>,
    /// Why an archive with `--yes` would refuse, or null.
    pub(super) refuses: Option<String>,
}

impl fmt::Display for WithYes {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        for row in &self.deletes {
            writeln!(
                formatter,
                "With --yes, mxv would delete the browser-test output {} ({}), and restore would not bring it back.",
                in_quotes(&row.named()),
                Size(row.bytes)
            )?;
        }
        for path in &self.keeps {
            writeln!(
                formatter,
                "With --yes, mxv would keep {} in the archive in place of deleting it.",
                in_quotes(path)
            )?;
        }
        if let Some(refuses) = &self.refuses {
            writeln!(formatter, "With --yes, mxv would refuse: {refuses}")?;
        }
        Ok(())
    }
}

/// Returns what an archive with `--yes` would do that `plan`, the plan of a
/// dry run without it, does not, or `None` when nothing differs. It plans
/// again only when a path is there that the two treat differently.
pub(super) fn with_yes(
    workspaces: &Workspaces<Git>,
    records: &Archives,
    asked: &Asked<'_>,
    plan: &ArchivePlan,
) -> Result<Option<WithYes>, crumbkit::Error> {
    let output = DisposableSet::test_output();
    let undeclared = plan
        .removal
        .ignored
        .iter()
        .filter_map(|item| item.split_once(": "))
        .any(|(_, path)| output.matches(path));
    if !undeclared && plan.removal.manifest.is_empty() {
        return Ok(None);
    }
    let options = unasked(plan.options, false);
    let planned = workspaces
        .plan_archive(records, asked.name(), options, Mode::DryRun)
        .map_err(MxvFailure::from)?;
    let found = match planned {
        ArchivePlanned::Ready(yes) => {
            let (now, then) = (
                DisposableRow::of(&plan.disposable),
                DisposableRow::of(&yes.disposable),
            );
            let missing = |rows: &[DisposableRow], row: &DisposableRow| {
                !rows.iter().any(|other| other.named() == row.named())
            };
            WithYes {
                keeps: now
                    .iter()
                    .filter(|row| missing(&then, row))
                    .map(DisposableRow::named)
                    .collect(),
                deletes: then.into_iter().filter(|row| missing(&now, row)).collect(),
                refuses: None,
            }
        }
        ArchivePlanned::Refused(refusal) => WithYes {
            refuses: Some(asked.refused(refusal).to_string()),
            ..WithYes::default()
        },
        // The records changed since the first plan, and the real run says so.
        ArchivePlanned::Finish(_) | ArchivePlanned::Unchanged(_) => WithYes::default(),
    };
    Ok((found != WithYes::default()).then_some(found))
}
