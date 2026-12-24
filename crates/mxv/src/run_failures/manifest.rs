//! The next steps and fields of a manifest that cannot be used.

use crumbkit::{Call, Field, Recovery};
use multiverse::{ManifestError, ManifestProblem, MysqlDatabaseProblem};

use crate::failures::shown;
use crate::failures::steps::{Steps, retry_after};
use crate::formats;
use crate::question::seen;

/// The hint for a database or role name that the checkout's folder makes
/// too long. Only the command that adds a checkout gives it a folder.
const SHORTER_FOLDER: &str =
    "give the checkout a shorter folder name with `--as` where a command adds it to a workspace";

/// Returns the next steps of a manifest that cannot be used, which the
/// workspace `workspace` reads, or no workspace yet.
pub(super) fn manifest_steps(error: &ManifestError, workspace: Option<&str>) -> Steps {
    let path = seen(&error.path);
    match &error.problem {
        ManifestProblem::UnknownKey { key } => {
            // A key that is not a plain name can be a secret, so the steps
            // name its line in place of the key.
            let key = key.as_ref().map_or_else(
                || "the unknown key on the line that the error names".to_owned(),
                |key| format!("`{key}`"),
            );
            let why = "because the manifest schema does not declare it";
            Steps::from(retry_after(format!("rename {key} in {path}, {why}")))
                .or(retry_after(format!("take {key} out of {path}, {why}")))
                .or(Recovery::Run(formats::show_manifest()))
        }
        ManifestProblem::Newer { .. } => {
            Recovery::hint("upgrade mxv to a version that reads this manifest version").into()
        }
        ManifestProblem::Reserved { section } => retry_after(format!(
            "take the section `{section}` out of {path}, because this version of mxv does not run it"
        ))
        .into(),
        ManifestProblem::Unreadable { .. } => retry_after(format!("make {path} readable")).into(),
        ManifestProblem::UnitName { name } => retry_after(format!(
            "rename the unit {} in {path} to 1 to 64 lowercase letters, digits, `-` and `_`, starting with a letter or a digit",
            multiverse::quoted(name)
        ))
        .into(),
        ManifestProblem::NameClash { name, other } => Steps::from(retry_after(format!(
            "rename {} in {path} or in {}",
            multiverse::quoted(name),
            seen(other)
        )))
        .or(Recovery::hint(
            "give one of the checkouts another folder, whose name prefixes its names, with `--as` where a command adds it to a workspace",
        )),
        ManifestProblem::ServiceClash { name, .. } => Steps::from(retry_after(format!(
            "declare `{name}` the same way in every service of the workspace, in {path}"
        )))
        .or(retry_after(format!(
            "rename `{name}` in one of the services, in {path}"
        ))),
        // The file's path is relative to the directory that the manifest's
        // paths start from, which is the workspace directory for the
        // workspace manifest of several checkouts, so the step names that
        // directory and never the checkout.
        ManifestProblem::StarmapFile { unit, file, .. } => Steps::from(retry_after(format!(
            "create the regular file {} below the directory that the paths of {path} are relative to",
            multiverse::quoted_path(file)
        )))
        .or(retry_after(format!(
            "change the `starmap` key of {} in {path}, or take it out",
            multiverse::quoted(unit)
        ))),
        ManifestProblem::PostgresNameTooLong { .. } => Recovery::hint(SHORTER_FOLDER).into(),
        ManifestProblem::MysqlDatabase {
            checkout,
            service,
            problem,
        } => match (&**problem, checkout) {
            (MysqlDatabaseProblem::TooLong { .. }, Some(_)) => {
                Recovery::hint(SHORTER_FOLDER).into()
            }
            (MysqlDatabaseProblem::AccountClash { .. }, _) => retry_after(
                "rename one of these units or mysql services in the mxv.toml that declares it",
            )
            .into(),
            _ => retry_after(format!(
                "rename the mysql service {} in {path}",
                multiverse::quoted(service)
            ))
            .into(),
        },
        ManifestProblem::NoCheckout { checkout, .. } => no_checkout(checkout, workspace).into(),
        _ if error.line.is_some() => {
            retry_after(format!("fix the line of {path} that the message names")).into()
        }
        ManifestProblem::Invalid { .. } | ManifestProblem::Unrunnable { .. } | _ => {
            retry_after(format!("fix what the message names in {path}")).into()
        }
    }
}

/// Returns the step that adds the checkout in the folder `checkout`, which a
/// unit names, to `workspace`. The repository is the one that the owner of
/// the file meant, which mxv cannot know, so the caller fills it in. A
/// folder that the message would not quote stays a placeholder. With no
/// workspace yet, the caller names the repository in the refused command.
fn no_checkout(checkout: &str, workspace: Option<&str>) -> Recovery {
    let folder = multiverse::is_quotable(checkout).then_some(checkout);
    let Some(workspace) = workspace else {
        return Recovery::hint(format!(
            "give the command the repository of that checkout too, with `--repo <PATH|ORIGIN> --as {}`",
            folder.unwrap_or("<FOLDER>")
        ));
    };
    let add = Call::new(&["add"])
        .value("workspace", workspace)
        .arg("repo");
    Recovery::Run(match folder {
        Some(folder) => add.value("folder", folder),
        None => add.arg("folder"),
    })
}

/// Returns the values at fault in a manifest that cannot be used.
pub(super) fn manifest_fields(error: &ManifestError) -> Vec<Field<'_>> {
    let mut fields = vec![Field::new("path", shown(&error.path))];
    if let Some(line) = error.line {
        fields.push(Field::new("line", line));
    }
    match &error.problem {
        ManifestProblem::UnknownKey { key } => {
            fields.extend(key.as_ref().map(|key| Field::new("key", key)));
        }
        ManifestProblem::Reserved { section } => fields.push(Field::new("section", section)),
        ManifestProblem::Newer { version } => fields.push(Field::new("version", *version)),
        // A name or a file that a message would not quote is left out of
        // the fields too, because a consumer prints what they hold.
        ManifestProblem::UnitName { name } => {
            fields.extend(multiverse::is_quotable(name).then(|| Field::new("unit", name)));
        }
        ManifestProblem::Invalid { message }
        | ManifestProblem::Unreadable { message }
        | ManifestProblem::Unrunnable { message } => {
            fields.push(Field::new("message", message));
        }
        ManifestProblem::NameClash { name, other } => {
            fields.extend(multiverse::is_quotable(name).then(|| Field::new("name", name)));
            fields.push(Field::new("other", shown(other)));
        }
        ManifestProblem::ServiceClash { name, message } => {
            fields.push(Field::new("name", name));
            fields.push(Field::new("message", message));
        }
        ManifestProblem::StarmapFile { unit, file, found } => {
            fields.extend(multiverse::is_quotable(unit).then(|| Field::new("unit", unit)));
            fields.extend(
                multiverse::quoted_path(file)
                    .is_quotable()
                    .then(|| Field::new("file", file.display().to_string())),
            );
            fields.push(Field::new("found", found.as_str()));
        }
        ManifestProblem::PostgresNameTooLong { checkout, service } => {
            fields.extend(
                multiverse::is_quotable(checkout).then(|| Field::new("checkout", checkout)),
            );
            fields.push(Field::new("service", service));
        }
        ManifestProblem::MysqlDatabase {
            checkout, service, ..
        } => {
            fields.extend(
                checkout
                    .as_deref()
                    .filter(|checkout| multiverse::is_quotable(checkout))
                    .map(|checkout| Field::new("checkout", checkout)),
            );
            fields.extend(multiverse::is_quotable(service).then(|| Field::new("service", service)));
        }
        ManifestProblem::NoCheckout {
            unit,
            checkout,
            name,
        } => {
            // A name that the message would not quote is left out too.
            for (key, value) in [("unit", unit), ("checkout", checkout), ("name", name)] {
                fields.extend(multiverse::is_quotable(value).then(|| Field::new(key, value)));
            }
        }
        _ => {}
    }
    fields
}
