//! What a word that should be the value of a `--repo` names: a repository on
//! this machine, an origin, or the last part of an origin that mxv has
//! fetched. The lookup contacts no origin.

use std::path::{Path, PathBuf};

use clap::Parser as _;
use crumbkit::Call;
use multiverse::{Backend as _, Error, Git, RepoOrigin, RepoSource, in_quotes};

use super::{Line, Offer};
use crate::calls::plain;
use crate::cli::{Cli, NewArgs, Verb};
use crate::failures::add::DRY_RUN;
use crate::failures::start::{GivenNew, GivenRepo};
use crate::verbs::parse_name;

/// The most origins of one name that a refusal offers.
const MOST_ORIGINS: usize = 5;

/// What a word names.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Named {
    /// One repository, with the value that `--repo` takes for it.
    One(String),
    /// Several origins that mxv has fetched: how many, and the short form of
    /// each one that a command line prints.
    Several(usize, Vec<String>),
    /// Nothing that mxv knows, or a repository that no command line prints.
    Nothing,
}

impl Named {
    /// Returns what `path`, a word of the caller, names. `mirrors` is the
    /// directory of the mirrors. It returns `None` when `--repo` refuses the
    /// value, which can hold a credential, and when the lookup fails.
    pub(super) fn of(path: &Path, mirrors: &Path) -> Option<Self> {
        let source = RepoSource::from_argument(path).ok()?;
        let word = path.to_str()?;
        if !plain(word) {
            return Some(Self::Nothing);
        }
        if let RepoSource::Origin(_) = source {
            return Some(Self::One(word.to_owned()));
        }
        if path.is_dir() {
            match Git.repository(path) {
                // `--repo` then says that the repository lacks an origin.
                Ok(_) | Err(Error::NoOrigin { .. }) => {
                    return Some(Self::One(word.to_owned()));
                }
                Err(Error::RepositoryNotFound { .. }) => {}
                Err(_) => return None,
            }
        }
        let mut origins = RepoOrigin::fetched_named(word, mirrors)?;
        // The count comes first, so two matches never read as one.
        let count = origins.len();
        origins.retain(|origin| plain(origin));
        Some(match (count, origins.len()) {
            (_, 0) => Self::Nothing,
            (1, _) => Self::One(origins.remove(0)),
            _ => Self::Several(count, origins),
        })
    }

    /// Returns the value for a step that leaves every choice to the caller.
    fn value(&self) -> Option<PathBuf> {
        match self {
            Self::One(value) => Some(PathBuf::from(value)),
            Self::Several(..) | Self::Nothing => None,
        }
    }
}

/// Returns the repository that the directory `path` is in, as a result names it:
/// its origin, or its top-level directory when it has none that mxv reads.
/// Returns `None` when `path` is an origin or no directory.
pub(super) fn of_directory(path: &Path) -> Option<String> {
    if matches!(RepoSource::from_argument(path), Ok(RepoSource::Origin(_))) || !path.is_dir() {
        return None;
    }
    let root = match Git.repository(path) {
        Ok(repository) => repository.root,
        Err(_) => path.canonicalize().ok()?,
    };
    let origin = Git.origin_url(&root).ok();
    Some(origin.map_or_else(
        || root.display().to_string(),
        |origin| origin.url().to_string(),
    ))
}

/// Returns the steps of a command whose `--repo` values are `words` and name
/// `named`, where `call` makes the command with a value for each, or with
/// `None` for one that the caller gives. A command with one word that names
/// several origins gets a step for each origin.
pub(super) fn offer(
    words: &[&Path],
    named: &[Named],
    call: impl Fn(Vec<Option<PathBuf>>) -> Call,
) -> Offer {
    if let ([word], [Named::Several(count, origins)]) = (words, named) {
        let more = if origins.len() > MOST_ORIGINS {
            format!("; the first {MOST_ORIGINS} are below")
        } else {
            String::new()
        };
        let offered = origins.iter().take(MOST_ORIGINS);
        let mut calls: Vec<Call> = offered
            .map(|origin| call(vec![Some(PathBuf::from(origin))]))
            .collect();
        // Two origins that no step can name leave the same step.
        calls.dedup();
        return Offer {
            choose: Some(format!(
                "choose the repository that you mean, because mxv has fetched {count} origins named {}{more}",
                in_quotes(&word.display())
            )),
            calls,
        };
    }
    call(named.iter().map(Named::value).collect()).into()
}

/// Returns the steps of `mxv new` with `args`, whose `--repo` values name
/// `named`, in a run that is a dry run when `dry_run` is true.
pub(super) fn new(args: &NewArgs, named: &[Named], dry_run: bool) -> Offer {
    let repos = &args.repos.repos;
    let words: Vec<&Path> = repos.iter().map(|repo| repo.path.as_path()).collect();
    offer(&words, named, |values| {
        let repos = repos.iter().cloned().map(GivenRepo::from).zip(values);
        let repos = repos.map(|(repo, value)| repo.at(value)).collect();
        GivenNew::of(args, repos, dry_run).again()
    })
}

/// Returns the steps of `mxv new NAME WORD...`, which has neither a `--repo`
/// nor a `--from`: the command with each word as a `--repo`.
pub(super) fn after_the_name(line: &Line<'_>, mirrors: &Path) -> Option<Offer> {
    let [name, words @ ..] = &line.bare[..] else {
        return None;
    };
    if words.is_empty() || line.has("repo") || line.has("from") {
        return None;
    }
    let text = |at: &usize| line.words.get(*at).copied();
    parse_name(text(name)?).ok()?;
    let mut typed = vec!["mxv", "new", text(name)?];
    // A `--branch` applies to the `--repo` before it, so a lone word comes
    // before each option, and each of several words stays in its place. A
    // comma list is several words.
    let lone = match words {
        [word] if !text(word)?.contains(',') => Some(*word),
        _ => None,
    };
    if let Some(word) = lone {
        typed.extend(["--repo", text(&word)?]);
    }
    for (at, word) in line.words.iter().enumerate() {
        if at == *name || at == line.command || lone == Some(at) {
            continue;
        }
        if words.contains(&at) {
            typed.push("--repo");
        }
        typed.push(word);
    }
    let Verb::New(args) = Cli::try_parse_from(typed).ok()?.verb else {
        return None;
    };
    let repos = args.repos.repos.iter();
    let named: Vec<Named> = repos
        .map(|repo| Named::of(&repo.path, mirrors))
        .collect::<Option<_>>()?;
    Some(new(&args, &named, line.has(DRY_RUN)))
}
