//! The further words of `mxv new NAME WORD...`, each of which stands for a
//! `--repo` when it names exactly one repository.

use std::path::{Path, PathBuf};

use clap::CommandFactory as _;
use clap::builder::StyledStr;
use clap::error::{ContextKind, ContextValue, ErrorKind};

use super::MIRRORS;
use super::repository::{self, Named};
use crate::cli::{Cli, RepoArg};

/// Returns the repository of each of `words`, with its place on the command
/// line. A lone word has the first place, so a `--branch` anywhere applies to
/// it, and each of several words keeps its own, so one applies to the word
/// before it. A comma list is several words.
///
/// # Errors
///
/// Refuses the first word, as clap refuses a word that no command takes, when
/// `sweeps`, because the archives of a sweep delete docker volumes and a line
/// that mxv refused before must delete nothing new. Refuses it too when a word
/// names no repository or several, holds a credential, or cannot be looked up.
pub(crate) fn repositories(
    words: Vec<(usize, PathBuf)>,
    sweeps: bool,
) -> Result<Vec<(usize, RepoArg)>, clap::Error> {
    let first = words.first().map(|(_, word)| word.clone());
    let found = if sweeps { None } else { named(words) };
    found.ok_or_else(|| {
        let mut refusal = clap::Error::new(ErrorKind::UnknownArgument);
        let word = first.unwrap_or_default().to_string_lossy().into_owned();
        refusal.insert(ContextKind::InvalidArg, ContextValue::String(word));
        if let Some(usage) = usage() {
            refusal.insert(ContextKind::Usage, ContextValue::StyledStr(usage));
        }
        refusal
    })
}

/// Returns the usage line of `mxv new`, which clap gives a refusal of its own.
fn usage() -> Option<StyledStr> {
    let mut tree = Cli::command();
    tree.build();
    Some(tree.find_subcommand_mut("new")?.render_usage())
}

/// Returns the repository of each of `words`, or `None` unless each names
/// exactly one.
fn named(words: Vec<(usize, PathBuf)>) -> Option<Vec<(usize, RepoArg)>> {
    // Without the directory of the mirrors, a word can still be a directory or an
    // origin.
    let mirrors = MIRRORS.with_borrow(Clone::clone).unwrap_or_default();
    let mut parts = Vec::new();
    for (place, word) in words {
        let word = word.to_str()?;
        parts.extend(word.split(',').map(|part| (place, part.to_owned())));
    }
    if let [(place, _)] = &mut parts[..] {
        *place = 0;
    }
    let repositories = parts.into_iter().map(|(place, part)| {
        let word = Path::new(&part);
        let Named::One(value) = Named::of(word, &mirrors)? else {
            return None;
        };
        let origin = if value == part {
            repository::of_directory(word)
        } else {
            Some(value.clone())
        };
        Some((place, RepoArg::meant(value, origin)))
    });
    repositories.collect()
}
