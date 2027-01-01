//! `mxv remove --archived`, which deletes an archive with its pins.

use crumbkit::{Prose, Run};
use multiverse::{ArchiveDeleted, Lifecycle, VolumesAsked};

use super::delete::Deletion;
use super::failure::Given;
use super::{ArchiveFailure, archives};
use crate::cli::RemoveArgs;
use crate::environment::Environment;
use crate::failures::MxvFailure;
use crate::rows::RemovalResult;
use crate::verbs::{configured, parse_name};

/// Deletes the archive that `args` names.
pub(crate) fn remove(
    output: &mut Run,
    environment: &Environment,
    args: &RemoveArgs,
) -> Result<Prose<RemovalResult>, crumbkit::Error> {
    let name = parse_name(&args.name)?;
    let given = Given::remove(args, output.is_dry_run());
    let workspaces = configured(environment)?;
    let records = archives(environment)?;
    let Some(archive) = records.read(&name).map_err(MxvFailure::from)? else {
        let path = environment.root()?.path.join(name.as_str());
        return Ok(Prose::new(RemovalResult::unchanged(
            &name,
            &path,
            true,
            output.is_dry_run(),
        )));
    };
    let runs = environment.runs()?;
    // The archive's record holds the last copy of the workspace's stable
    // id, so its deletion deletes the workspace's Keychain items too.
    let lifecycle =
        Lifecycle::new(&workspaces, &records, &runs).with_forget(multiverse::forget_keychain);
    let Deletion {
        services,
        mut warnings,
    } = Deletion::plan(environment, &lifecycle, &archive)?;
    if output.is_dry_run() {
        return Ok(Prose::new(
            RemovalResult::of_archive(&archive, Vec::new(), warnings, true)
                .with_services(services.as_deref()),
        ));
    }
    let mut text = format!(
        "Delete the archive {name} and its pins? `mxv restore` cannot bring the workspace back afterwards."
    );
    text.push_str(&crate::verbs::services_clause(services.as_deref()));
    text.push_str(crate::failures::removal::SECRETS_CLAUSE);
    crate::question::confirm(output, args.yes, &text)?;
    // Under the lock, the library reads the archive again and deletes only
    // the archive that the question was about.
    let asked = VolumesAsked::new();
    let outcome = lifecycle
        .delete_archive(&archive, &asked)
        .map_err(MxvFailure::from)?;
    match outcome {
        ArchiveDeleted::Done(removed) => {
            warnings.extend(removed.warnings);
            Ok(Prose::new(
                RemovalResult::of_archive(&removed.archive, Vec::new(), warnings, false)
                    .with_services(removed.services.as_deref())
                    .with_secrets(removed.secrets),
            ))
        }
        // Another run deleted the archive after the question.
        ArchiveDeleted::Unchanged => {
            let path = environment.root()?.path.join(name.as_str());
            Ok(Prose::new(RemovalResult::unchanged(
                &name, &path, true, false,
            )))
        }
        ArchiveDeleted::Changed => Err(ArchiveFailure::Changed {
            given,
            name: name.to_string(),
        }
        .into()),
    }
}
