//! The refusal of a `--repo WORD` of `mxv new` or `mxv add` that names no
//! repository, with the command that names the origin that the caller means.

use std::path::Path;

use crumbkit::{FieldValue, Recovery};
use multiverse::in_quotes;

use super::repository::{Named, new, offer};
use super::{Offer, Places};
use crate::caller::Told;
use crate::calls::prints;
use crate::cli::{AddArgs, NewArgs};
use crate::environment::Environment;
use crate::failures::REPOSITORY_NOT_FOUND;
use crate::failures::add::Given;
use crate::failures::steps::Steps;

/// Returns `error`, with which `mxv new` refused `args`, with the steps that
/// name the repositories as `--repo` takes them.
pub(crate) fn of_new(
    error: crumbkit::Error,
    environment: &Environment,
    args: &NewArgs,
    dry_run: bool,
) -> crumbkit::Error {
    let words: Vec<&Path> = args.repos.repos.iter().map(|repo| &*repo.path).collect();
    told(error, environment, &words, |named| {
        new(args, named, dry_run)
    })
}

/// Returns `error`, with which `mxv add` refused `args`, with the step that
/// names the repository as `--repo` takes it. `given` is what the caller gave.
pub(crate) fn of_add(
    error: crumbkit::Error,
    environment: &Environment,
    args: &AddArgs,
    given: &Given,
) -> crumbkit::Error {
    let words: Vec<&Path> = args.repo.as_deref().into_iter().collect();
    told(error, environment, &words, |named| {
        offer(&words, named, |mut values| {
            given.clone().with_repo(values.pop().flatten()).again()
        })
    })
}

/// Returns `error`, the refusal of a command whose `--repo` values are
/// `words`, with the steps of `call`, or as it was when it is another refusal,
/// the refused value is a path, or a lookup fails.
fn told(
    error: crumbkit::Error,
    environment: &Environment,
    words: &[&Path],
    call: impl Fn(&[Named]) -> Offer,
) -> crumbkit::Error {
    match steps(&error, environment, words, call) {
        Some(steps) => Told { error, steps }.into(),
        None => error,
    }
}

/// Returns the steps that [`told`] gives `error`.
fn steps(
    error: &crumbkit::Error,
    environment: &Environment,
    words: &[&Path],
    call: impl Fn(&[Named]) -> Offer,
) -> Option<Steps> {
    let refused = refused(error, words)?;
    let mirrors = Places::of(environment)?.mirrors;
    let named: Vec<Named> = words
        .iter()
        .map(|word| Named::of(word, &mirrors))
        .collect::<Option<_>>()?;
    if named.get(refused) == Some(&Named::Nothing) {
        return Some(nothing_named(words.get(refused)?).into());
    }
    let Offer { choose, calls } = call(&named);
    if !calls.iter().all(prints) {
        return None;
    }
    let hint = choose.map(Recovery::hint);
    let mut steps = hint.into_iter().chain(calls.into_iter().map(Recovery::Run));
    Some(Steps {
        recovery: steps.next()?,
        alternatives: steps.collect(),
    })
}

/// Returns the place in `words` of the value that `error` refuses because it
/// names no repository, or `None` for another refusal and for a path.
fn refused(error: &crumbkit::Error, words: &[&Path]) -> Option<usize> {
    let failure = error.failure();
    if failure.code() != REPOSITORY_NOT_FOUND {
        return None;
    }
    let fields = failure.fields();
    let path = fields.iter().find(|field| field.name() == "path")?;
    let FieldValue::Text(path) = path.value() else {
        return None;
    };
    if path.contains('/') {
        return None;
    }
    words.iter().position(|word| word.to_str() == Some(path))
}

/// Returns the step of a refusal of `word`, which names nothing that mxv
/// knows.
fn nothing_named(word: &Path) -> Recovery {
    Recovery::hint(format!(
        "pass --repo the path of a git repository that has a working tree, or an origin such as github.com/<OWNER>/<NAME>; mxv has fetched no origin named {} whose address you gave it",
        in_quotes(&word.display())
    ))
}
