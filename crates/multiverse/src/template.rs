//! The templates that `mxv new` copies into a new workspace as its
//! workspace manifest.
//!
//! A template is a manifest with one more top-level table, `[template]`,
//! which lists the origins it is for. A key after a table header belongs
//! to that table, so the manifest's own top-level keys, such as `ports`,
//! come before every table:
//!
//! ```toml
//! ports = ["web"]
//!
//! [processes.web]
//! argv = ["npm", "run", "dev"]
//! ports = { PORT = "web" }
//!
//! [template]
//! origins = ["github.com/acme/app", "git@gitlab.example.com:team/app.git"]
//! ```
//!
//! An origin is written as a URL that git accepts, such as
//! `https://github.com/acme/app` or `git@github.com:acme/app.git`, or as a
//! host and path without a scheme, such as `github.com/acme/app` or
//! `github.com:443/acme/app`, where digits after the colon are a port.
//! Origins are compared by their normalised form, the key of their
//! mirror, so the `https` and `ssh` forms of a repository match each
//! other. The host is compared in lower case, and the path as written, so
//! `github.com/Acme/app` does not match `github.com/acme/app`.
//!
//! `[template]` holds only `origins`. When mxv copies the template, it
//! removes the table's header and keys, from the header to the next table
//! header, and keeps every comment and blank line.
//!
//! A template is the person's own, like the config file, so its
//! `disposable` globs are deleted without asking once it is copied. mxv
//! therefore reads only a template that is a regular file, never a
//! symbolic link, and that lies outside the root of the workspaces, where
//! a checkout could write it.
//!
//! A template that mxv cannot use, such as one that is not TOML, is never
//! copied. When the origins it lists can be read and include the
//! repository's, `mxv new` fails, because the person meant it for the
//! repository. Otherwise mxv skips it and returns a warning that names it.

use std::path::{Path, PathBuf};

use crate::error::Error;
use crate::manifest::ManifestCopy;
use crate::printable::in_quotes;
use crate::repo_url::RepoUrl;
use crate::store;

mod read;
#[cfg(test)]
mod tests;

use read::{Read, read};

/// The top-level table of a template that lists the origins it is for.
pub const TEMPLATE_TABLE: &str = "template";

/// A template that matches a repository's origin, ready to be copied.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Template {
    /// The template's file.
    pub path: PathBuf,
    /// The template's text without its `[template]` table, which is a
    /// manifest that parses, with the permission bits of the template's file.
    pub manifest: ManifestCopy,
}

/// What [`find`] found in the directory of templates.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Found {
    /// The one template whose `[template]` table lists the origin, or
    /// `None`.
    pub template: Option<Template>,
    /// One sentence for each template that mxv cannot use and skipped,
    /// because the origins it lists cannot be read or do not include the
    /// repository's.
    pub skipped: Vec<String>,
}

/// Returns the template in `dir` whose `[template]` table lists `url`, the
/// origin of the repository at `repository`, and the templates it skipped.
/// It finds none when `dir` holds no such template or does not exist.
/// mxv reads each `*.toml` file in `dir`, in name order, and ignores every
/// other entry. `root` is the root of the workspaces, under which no
/// template may lie.
///
/// # Errors
///
/// Returns [`Error::TemplateInvalid`] for a template that lists the origin
/// and cannot be used: one that is not a manifest with a valid
/// `[template]` table, has a `[template]` table that mxv cannot remove
/// cleanly, is a symbolic link, or lies under `root`. It returns
/// [`Error::TemplateAmbiguous`] when more than one template matches.
pub fn find(dir: &Path, url: &RepoUrl, repository: &Path, root: &Path) -> Result<Found, Error> {
    let Some(key) = crate::mirror::key(&url.to_string(), repository) else {
        return Ok(Found::default());
    };
    let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let mut matched: Vec<Read> = Vec::new();
    let mut skipped = Vec::new();
    for path in files(dir)? {
        match read(&path, dir, &root) {
            Ok(read) if read.keys.contains(&key) => matched.push(read),
            Ok(_) => {}
            Err(fault) if fault.keys.as_ref().is_some_and(|keys| keys.contains(&key)) => {
                return Err(fault.error);
            }
            Err(fault) => skipped.push(match fault.error {
                Error::TemplateInvalid { path, message } => format!(
                    "mxv skipped the template {}, which it cannot use: {message}",
                    in_quotes(&path.display())
                ),
                other @ (Error::RepositoryNotFound { .. }
                | Error::NoOrigin { .. }
                | Error::OriginRefused { .. }
                | Error::EmptyOrigin { .. }
                | Error::NoDefaultBranch { .. }
                | Error::OriginNoBranch { .. }
                | Error::AddressUnknown { .. }
                | Error::ProgramMissing { .. }
                | Error::CommandFailed { .. }
                | Error::TimedOut { .. }
                | Error::StateUnreadable { .. }
                | Error::Unwritable { .. }
                | Error::CorruptRecord { .. }
                | Error::Inaccessible { .. }
                | Error::MismatchedRecord { .. }
                | Error::RecordMissing { .. }
                | Error::StateChanged { .. }
                | Error::TransitionRefused { .. }
                | Error::MismatchedCheckout { .. }
                | Error::WrongLock { .. }
                | Error::HostMismatch { .. }
                | Error::OtherHost { .. }
                | Error::HostDataTooLarge { .. }
                | Error::HostHookFailed { .. }
                | Error::HostFileUnkeepable { .. }
                | Error::HostFilesTooMany { .. }
                | Error::HostFileTooLarge { .. }
                | Error::HostFilesTooLarge { .. }
                | Error::ArchiveUnfinished { .. }
                | Error::NewerRecord { .. }
                | Error::ProcessUnstartable { .. }
                | Error::ProcessTable { .. }
                | Error::UnsupportedOs { .. }
                | Error::Busy { .. }
                | Error::GrantsBusy { .. }
                | Error::KeychainRefused { .. }
                | Error::DatedNamesTaken { .. }
                | Error::StoppedRestoreHoldsOtherFiles { .. }
                | Error::MirrorBusy { .. }
                | Error::MirrorFetchFailed { .. }
                | Error::SshRefused { .. }
                | Error::TemplateAmbiguous { .. }
                | Error::ManifestUntrusted { .. }
                | Error::NoFreePort { .. }
                | Error::DockerMissing { .. }
                | Error::DockerComposeMissing { .. }
                | Error::DockerNoAddressPool { .. }
                | Error::DockerUnavailable { .. }
                | Error::DockerFailed { .. }
                | Error::DockerForeign { .. }
                | Error::Phase { .. }) => format!("mxv skipped a template: {other}"),
            }),
        }
    }
    if matched.len() > 1 {
        return Err(Error::TemplateAmbiguous {
            origin: url.to_string(),
            templates: matched.into_iter().map(|read| read.path).collect(),
        });
    }
    Ok(Found {
        template: matched.pop().map(|read| Template {
            path: read.path,
            manifest: read.manifest,
        }),
        skipped,
    })
}

/// Returns the `*.toml` files in `dir`, in name order, or none when `dir`
/// does not exist.
fn files(dir: &Path) -> Result<Vec<PathBuf>, Error> {
    let entries = store::entries_if_present(dir).map_err(|source| Error::Inaccessible {
        path: dir.to_path_buf(),
        source,
    })?;
    let mut files = Vec::new();
    for entry in entries {
        let path = entry.path();
        if path
            .extension()
            .is_some_and(|extension| extension == "toml")
        {
            files.push(path);
        }
    }
    files.sort();
    Ok(files)
}
