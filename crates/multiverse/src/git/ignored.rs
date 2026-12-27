//! Asks git which folders of a checkout it ignores and whether it tracks a file
//! under a path, for the rule that lets a
//! sandboxed process write a build folder without a person's yes.
//!
//! Only the rules of the checkout count: its `.gitignore` files and its
//! `.git/info/exclude`. A sandboxed process can write neither without a yes,
//! because the checkout's `.git` is read-only to it. The global excludes file of
//! the person does not count, because `HOME`, `XDG_CONFIG_HOME` and git's config
//! variables name it, and whoever starts mxv, such as a coding agent, sets those.
//!
//! git fetches nothing here. In a partial clone whose sparse checkout leaves out a
//! `.gitignore` and whose object of that file is missing, git skips its rules
//! without an error. A folder that they exclude from an outer rule, as `!build/`
//! does, then counts as ignored. A folder with a tracked file still does not.

use std::collections::BTreeMap;
use std::path::Path;

use super::run_sealed;
use crate::error::Error;

#[cfg(test)]
mod tests;

/// The operation that an error of [`ignores_folders`] names.
const OPERATION: &str = "check-ignore";

/// The operation that an error of [`tracks_in_any_case`] names.
const LISTING: &str = "ls-files";

/// Returns for each of `folders`, a path relative to `checkout` without `.` or
/// `..`, whether git ignores it there. A folder that holds a tracked file is not
/// ignored. A folder that does not exist yet is ignored when a rule names it.
/// `env` holds the caller's `PATH` and `HOME`, the only variables of the caller
/// that reach git.
///
/// # Errors
///
/// Returns the errors of a git command. git fails for all of `folders` when one
/// is a symbolic link, lies behind one or lies in a submodule, and when
/// `checkout` holds no `.git`. An answer that does not name each folder in order
/// is an error too.
pub(crate) fn ignores_folders(
    checkout: &Path,
    env: &BTreeMap<String, String>,
    folders: &[String],
) -> Result<Vec<bool>, Error> {
    // The `./` keeps git from reading a name that starts with `:` as a pattern.
    // The `/` at the end says that the path is a folder, also before it exists.
    let asked: Vec<String> = folders
        .iter()
        .map(|folder| format!("./{folder}/"))
        .collect();
    let mut input = Vec::new();
    for path in &asked {
        input.extend_from_slice(path.as_bytes());
        input.push(0);
    }
    // `--verbose --non-matching` names the rule that decided each path, or none,
    // so a rule that starts with `!` never reads as an ignored path.
    let args = [
        "check-ignore",
        "-z",
        "--verbose",
        "--non-matching",
        "--stdin",
    ];
    let answered = run_sealed(checkout, env, &args, input, OPERATION)?;
    if !matches!(answered.status.code(), Some(0 | 1)) {
        return Err(answered.failure(OPERATION, checkout));
    }
    rules(&answered.stdout, &asked).ok_or_else(|| Error::CommandFailed {
        operation: OPERATION,
        dir: checkout.to_path_buf(),
        code: answered.status.code(),
        message: "git gave an answer that mxv cannot read".to_owned(),
    })
}

/// Reports whether the index of `checkout` holds a file at or below one of
/// `paths`, relative to `checkout`, whatever the letter case of its ASCII
/// letters. The index names a tracked file also when the checkout lacks it, as a
/// sparse one does. `env` is that of [`ignores_folders`].
///
/// # Errors
///
/// Returns the errors of a git command, such as for a `checkout` without a
/// `.git`.
pub(crate) fn tracks_in_any_case(
    checkout: &Path,
    env: &BTreeMap<String, String>,
    paths: &[String],
) -> Result<bool, Error> {
    // `checkout` is the top of its work tree, because the sealed command names
    // its own `.git` as the git directory and fails without one. `literal` keeps
    // git from reading a `*` of the path as a pattern.
    let paths = paths.iter();
    let paths: Vec<String> = paths
        .map(|path| format!(":(top,literal,icase){path}"))
        .collect();
    let mut args = vec!["ls-files", "-z", "--cached", "--"];
    args.extend(paths.iter().map(String::as_str));
    let listed = run_sealed(checkout, env, &args, Vec::new(), LISTING)?.ok(LISTING, checkout)?;
    Ok(!listed.is_empty())
}

/// Reads `printed`, which holds four parts for each path of `asked`, each with a
/// NUL after it: the file of the rule, its line, the rule and the path. The first
/// three are empty for a path that no rule names. Returns whether a rule ignores
/// each path, or `None` when `printed` is anything else.
fn rules(printed: &str, asked: &[String]) -> Option<Vec<bool>> {
    let mut parts = printed.strip_suffix('\0')?.split('\0');
    let mut ignored = Vec::with_capacity(asked.len());
    for path in asked {
        let (_file, _line, rule) = (parts.next()?, parts.next()?, parts.next()?);
        if parts.next()? != path {
            return None;
        }
        ignored.push(!rule.is_empty() && !rule.starts_with('!'));
    }
    parts.next().is_none().then_some(ignored)
}
