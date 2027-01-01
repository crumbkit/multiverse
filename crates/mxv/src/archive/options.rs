//! What each caller lets an archive do, from the config file's
//! `archive_max_file` and the caller's flags.

use multiverse::{ARCHIVE_MAX_FILE, ArchiveOptions, WorkspaceName};

use super::ArchiveArgs;
use crate::environment::Environment;

/// Returns the options of an archive of the workspace `name` with `args`,
/// from the config file's `archive_max_file`.
pub(crate) fn options(
    environment: &Environment,
    _name: &WorkspaceName,
    args: &ArchiveArgs,
) -> Result<ArchiveOptions, crumbkit::Error> {
    let max_file = environment
        .config()?
        .archive_max_file
        .unwrap_or(ARCHIVE_MAX_FILE);
    Ok(ArchiveOptions::new(args.force, false).with_max_file(max_file))
}
