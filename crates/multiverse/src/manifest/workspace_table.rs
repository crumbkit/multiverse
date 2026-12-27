//! The `[workspace]` table of a repository's committed `mxv.toml`, whose one
//! key, `repos`, lists the origins that `mxv new --from` checks out beside
//! the repository.
//!
//! ```toml
//! [workspace]
//! repos = ["github.com/acme/auth", "github.com/acme/billing"]
//! ```
//!
//! Whoever can commit to the repository writes the table, so mxv trusts
//! nothing in it: an entry names a hosted repository to fetch, and never a
//! path, a `file://` URL or an option of git. No refusal prints a refused
//! entry, because a token can be written where an origin belongs. The table
//! changes nothing about the manifest that holds it, and every other command
//! goes on without it.

use std::path::Path;

use schemars::JsonSchema;
use serde::Deserialize;
use toml::Spanned;
use toml::de::DeTable;

use super::not_parsed::Stage;
use super::{Errors, MOST_MANIFEST_BYTES, ManifestError, ManifestProblem};
use crate::host::ManifestNames;
use crate::mirror::RepoOrigin;
use crate::printable::{in_quotes, printable};
use crate::repo_url::RepoUrlError;

#[cfg(test)]
mod tests;

/// The most entries of `repos` that mxv reads. The limit counts entries. It
/// does not bound the size of what they name.
pub(super) const MOST_REPOS: usize = 32;

/// What `[workspace]` holds, as TOML holds it.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct RawWorkspace {
    /// The origins of the repositories, such as "github.com/acme/auth", in
    /// the order to check them out. None is a path or a `file://` URL, none
    /// stands twice, and none is the repository of this file.
    #[schemars(with = "Vec<String>", length(max = MOST_REPOS))]
    repos: Spanned<Vec<Spanned<String>>>,
}

/// A manifest of which only `[workspace]` is read.
#[derive(Deserialize)]
pub(super) struct WorkspaceFile {
    /// The table.
    workspace: Option<RawWorkspace>,
}

/// Returns the table of the manifest that `errors` names, or `None` when it
/// has none. It leaves every other table unread.
fn table(errors: &Errors<'_>) -> Result<Option<RawWorkspace>, ManifestError> {
    DeTable::parse(errors.text).map_err(|error| errors.of_toml(Stage::Syntax, &error))?;
    let file: WorkspaceFile =
        toml::from_str(errors.text).map_err(|error| errors.of_toml(Stage::Schema, &error))?;
    Ok(file.workspace)
}

/// Returns the warning of a `[workspace]` table whose keys or value types
/// `mxv new --from` refuses, or `None`. Every other command goes on without
/// the table, so a mistake in it stops no app.
pub(super) fn warning(errors: &Errors<'_>) -> Option<String> {
    let refused = table(errors).err()?;
    Some(format!(
        "{refused}; only `mxv new --from` reads `[workspace]`, and it refuses this table"
    ))
}

/// Returns the origins that the `[workspace]` table of the manifest `text`
/// lists, in its order, or `None` when `text` has no such table. `path` is
/// what an error names as the file, `own` is the mirror key of the repository
/// that holds the file, and `names` are those of the host that reads it.
///
/// # Errors
///
/// Returns a [`ManifestError`], which names the line and holds no part of a
/// refused entry, for a text of more than [`MOST_MANIFEST_BYTES`], a text
/// that is not TOML, a table with another shape, more than [`MOST_REPOS`]
/// entries, an entry that is not a hosted origin, and a repository that is
/// listed twice or that holds the file.
pub(crate) fn repos(
    text: &str,
    path: &Path,
    own: &Path,
    names: &ManifestNames,
) -> Result<Option<Vec<RepoOrigin>>, ManifestError> {
    let errors = Errors { path, text, names };
    if u64::try_from(text.len()).unwrap_or(u64::MAX) > MOST_MANIFEST_BYTES {
        let message = format!("the manifest is larger than {MOST_MANIFEST_BYTES} bytes");
        return Err(errors.at(None, ManifestProblem::Invalid { message }));
    }
    let Some(RawWorkspace { repos: listed }) = table(&errors)? else {
        return Ok(None);
    };
    let entries = listed.get_ref();
    if entries.len() > MOST_REPOS {
        let message = format!(
            "`[workspace]` lists {} repositories, and mxv reads at most {MOST_REPOS}",
            entries.len()
        );
        return Err(errors.invalid(&listed.span(), message));
    }
    let mut origins: Vec<RepoOrigin> = Vec::with_capacity(entries.len());
    for entry in entries {
        let refused = |message| errors.invalid(&entry.span(), message);
        let origin = hosted(entry.get_ref()).map_err(|refusal| refused(not_hosted(refusal)))?;
        // Two spellings of one repository, such as its https and ssh URLs,
        // share a key.
        if origin.key() == own {
            return Err(refused(format!(
                "`[workspace]` lists {}, the repository that holds this file, which `--from` checks out first in any case",
                in_quotes(&origin)
            )));
        }
        if origins.iter().any(|earlier| earlier.key() == origin.key()) {
            return Err(refused(format!(
                "`[workspace]` lists {} twice",
                in_quotes(&origin)
            )));
        }
        origins.push(origin);
    }
    Ok(Some(origins))
}

/// Returns the hosted repository that the entry `text` names, or why it names
/// none. An origin without a key is one that no host holds, such as a
/// `file://` URL.
fn hosted(text: &str) -> Result<RepoOrigin, RepoUrlError> {
    if printable(text) != text {
        return Err(RepoUrlError::Character);
    }
    let origin = RepoOrigin::parse(text)?;
    if origin.origin_key().is_none() {
        return Err(RepoUrlError::Malformed);
    }
    Ok(origin)
}

/// Returns the sentence of an entry refused for `refusal`. It holds no part
/// of the entry, and the error's line says where the entry is.
fn not_hosted(refusal: RepoUrlError) -> String {
    let entry = match refusal {
        RepoUrlError::UserInfo | RepoUrlError::Query => format!("a URL {refusal}"),
        RepoUrlError::Scheme
        | RepoUrlError::Option
        | RepoUrlError::Malformed
        | RepoUrlError::Character
        | RepoUrlError::Port
        | RepoUrlError::Host => {
            "an entry that is not an origin such as `github.com/acme/app`".to_owned()
        }
    };
    format!("`[workspace]` lists {entry}; a committed table may list only origins")
}
