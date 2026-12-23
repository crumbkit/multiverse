//! The recovery and fields of a manifest that cannot be used.

use crumbkit::{Call, Field, Recovery};
use multiverse::{ManifestError, ManifestProblem};

use crate::failures::shown;
use crate::question::seen;

/// The hint for a database or role name that the checkout's folder makes
/// too long.
const SHORTER_FOLDER: &str = "give the checkout a shorter folder name with `--as`";

/// Returns the recovery of a manifest that cannot be used.
pub(super) fn manifest_recovery(error: &ManifestError) -> Recovery {
    match &error.problem {
        ManifestProblem::UnknownKey { key } => Recovery::hint(match key {
            Some(key) => format!(
                "remove or rename `{key}` in {}, because the manifest schema does not declare it",
                seen(&error.path)
            ),
            // A key that is not a plain name can be a secret, so the hint
            // names its line in place of the key.
            None => format!(
                "remove or rename the unknown key on the line that the error names in {}, because the manifest schema does not declare it",
                seen(&error.path)
            ),
        }),
        ManifestProblem::Newer { .. } => {
            Recovery::hint("upgrade mxv to a version that reads this manifest version")
        }
        ManifestProblem::Reserved { section } => Recovery::hint(format!(
            "remove the section `{section}` from {}, because this version of mxv does not run it",
            seen(&error.path)
        )),
        ManifestProblem::Unreadable { .. } => {
            Recovery::hint(format!("make {} readable", seen(&error.path)))
        }
        ManifestProblem::UnitName { name } => Recovery::hint(format!(
            "rename the unit {} in {} to 1 to 64 lowercase letters, digits, `-` and `_`, starting with a letter or a digit",
            multiverse::quoted(name),
            seen(&error.path)
        )),
        ManifestProblem::NameClash { name, other } => Recovery::hint(format!(
            "rename {} in {} or in {}, or give one of the checkouts another folder, whose name prefixes its names, with `--as`",
            multiverse::quoted(name),
            seen(&error.path),
            seen(other)
        )),
        ManifestProblem::ServiceClash { name, .. } => Recovery::hint(format!(
            "declare `{name}` the same way in every service of the workspace, or rename it in one of them, in {}",
            seen(&error.path)
        )),
        // The file's path is relative to the directory that the manifest's
        // paths start from, which is the workspace directory for the
        // workspace manifest of several checkouts, so the hint names that
        // directory and never the checkout.
        ManifestProblem::StarmapFile { unit, file, .. } => Recovery::hint(format!(
            "create the regular file {} below the directory that the paths of {} are relative to, or change or remove the `starmap` key of {} in that manifest",
            multiverse::quoted_path(file),
            seen(&error.path),
            multiverse::quoted(unit)
        )),
        ManifestProblem::PostgresNameTooLong { .. } => Recovery::hint(SHORTER_FOLDER),
        ManifestProblem::MysqlDatabase {
            checkout: Some(_),
            problem,
            ..
        } if matches!(**problem, multiverse::MysqlDatabaseProblem::TooLong { .. }) => {
            Recovery::hint(SHORTER_FOLDER)
        }
        ManifestProblem::MysqlDatabase { problem, .. }
            if matches!(
                **problem,
                multiverse::MysqlDatabaseProblem::AccountClash { .. }
            ) =>
        {
            Recovery::hint(
                "rename one of these units or mysql services in the mxv.toml that declares it",
            )
        }
        ManifestProblem::MysqlDatabase { service, .. } => Recovery::hint(format!(
            "rename the mysql service {} in {}",
            multiverse::quoted(service),
            seen(&error.path)
        )),
        // The repository is the one the owner of the file meant, which
        // mxv cannot know, so the call leaves it for the caller to fill.
        // A folder that the message would not quote stays a placeholder.
        ManifestProblem::NoCheckout { checkout, .. } => {
            let add = Call::new(&["add"]).arg("repo");
            Recovery::Run(if multiverse::is_quotable(checkout) {
                add.value("folder", checkout)
            } else {
                add.arg("folder")
            })
        }
        _ if error.line.is_some() => Recovery::hint(format!(
            "fix the line of {} that the message names",
            seen(&error.path)
        )),
        ManifestProblem::Invalid { .. } | ManifestProblem::Unrunnable { .. } => Recovery::hint(
            format!("fix what the message names in {}", seen(&error.path)),
        ),
        _ => Recovery::hint(format!(
            "fix what the message names in {}",
            seen(&error.path)
        )),
    }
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
