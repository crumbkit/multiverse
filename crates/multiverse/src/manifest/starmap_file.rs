//! Checks the starmap file that a process names: its path, and the file on
//! disk.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use toml::Spanned;

use super::process::Root;
use super::{Errors, ManifestError, ManifestProblem, StarmapFound};
use crate::name::{quoted, quoted_path};

/// Checks the `starmap` value `raw` of the process `process` against the
/// path rules, and when `root` names a directory on disk, checks that the
/// file is a regular file inside it. Returns the normalised path.
pub(super) fn check_starmap(
    errors: &Errors<'_>,
    process: &str,
    raw: &Spanned<String>,
    root: &Root<'_>,
) -> Result<PathBuf, ManifestError> {
    let names = match starmap_problem(raw.get_ref(), root.checkouts) {
        Ok(names) => names,
        Err(reason) => {
            let rule = if root.checkouts.is_empty() {
                "a path relative to the checkout, such as `cli/starmap.toml`".to_owned()
            } else {
                format!(
                    "a path relative to the workspace's directory inside one of its checkouts, such as {}",
                    crate::printable::inside_first(root.checkouts, "starmap.toml")
                )
            };
            return Err(errors.invalid(
                &raw.span(),
                format!(
                    "the starmap file {} of {process_q} {reason}; a starmap file is {rule}",
                    quoted_path(Path::new(raw.get_ref())),
                    process_q = quoted(process)
                ),
            ));
        }
    };
    let file: PathBuf = names.iter().collect();
    if let Some(checkout) = root.checkout {
        // A workspace manifest's file must stay inside the checkout that
        // its first name is.
        let inside = match names.first() {
            Some(folder) if !root.checkouts.is_empty() => checkout.join(folder),
            _ => checkout.to_path_buf(),
        };
        if let Err(found) = starmap_file_found(&checkout.join(&file), &inside) {
            return Err(errors.at(
                Some(&raw.span()),
                ManifestProblem::StarmapFile {
                    unit: process.to_owned(),
                    file,
                    found,
                },
            ));
        }
    }
    Ok(file)
}

/// Returns the names of the `starmap` value `value`, without the empty
/// and `.` names that a leading `./` and repeated or trailing `/` make, or
/// why the value breaks the path rules: it is empty once normalised,
/// starts with `/` or holds a `..` name. A workspace manifest of several
/// checkouts, whose folders are `checkouts`, must name a file inside one
/// of them. jumpgate applies the same rules.
fn starmap_problem<'a>(value: &'a str, checkouts: &[String]) -> Result<Vec<&'a str>, String> {
    if value.starts_with('/') {
        return Err("is absolute".to_owned());
    }
    let names: Vec<&str> = value
        .split('/')
        .filter(|name| !name.is_empty() && *name != ".")
        .collect();
    if names.contains(&"..") {
        return Err("holds `..`".to_owned());
    }
    let Some(first) = names.first() else {
        return Err("is empty".to_owned());
    };
    if !checkouts.is_empty() && !checkouts.iter().any(|folder| folder == first) {
        return Err(format!(
            "lies in none of the workspace's checkouts, {}",
            checkouts
                .iter()
                .map(crate::printable::in_quotes)
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    Ok(names)
}

/// Checks that `file` is a regular file, is not a symbolic link, and stays
/// inside the directory `inside` once the links of its parent directories
/// are resolved, or returns what is there instead.
pub(crate) fn starmap_file_found(file: &Path, inside: &Path) -> Result<(), StarmapFound> {
    let metadata = match fs::symlink_metadata(file) {
        Ok(metadata) => metadata,
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            return Err(StarmapFound::Missing);
        }
        Err(_) => return Err(StarmapFound::Unreadable),
    };
    if metadata.file_type().is_symlink() {
        return Err(StarmapFound::Link);
    }
    if !metadata.file_type().is_file() {
        return Err(StarmapFound::NotAFile);
    }
    let (Ok(resolved), Ok(root)) = (file.canonicalize(), inside.canonicalize()) else {
        return Err(StarmapFound::Unreadable);
    };
    if resolved.starts_with(&root) {
        Ok(())
    } else {
        Err(StarmapFound::Link)
    }
}
