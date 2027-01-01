//! What a fetch reports about each reference that it asked for.
//!
//! `git fetch --porcelain --verbose` prints the commit at which the origin has
//! each branch and tag, also for one that did not move. The option came with
//! git 2.41, and mxv does without the report where git does not know it.

use std::sync::{Mutex, PoisonError};

use super::heads::is_cut;
use super::shared_names::Held;
use super::{LOCAL_DEADLINE, run_in_holder};
use crate::backend::RefHolder;
use crate::error::Error;

/// How git exits when it does not know an option.
const UNKNOWN_OPTION: i32 = 129;

/// The options of a fetch that prints a report.
const REPORT: &[&str] = &["--porcelain", "--verbose"];

/// The options of a fetch without a report.
const QUIET: &[&str] = &["--quiet"];

/// Returns the options of `git fetch` that decide what it prints: those of a
/// report, or `--quiet` alone where git does not know them. `holder` is the
/// repository of the fetch.
///
/// # Errors
///
/// Returns the failure to ask git whether it knows them.
pub(super) fn options(holder: RefHolder<'_>) -> Result<&'static [&'static str], Error> {
    static KNOWN: Mutex<Option<bool>> = Mutex::new(None);
    known_options(&KNOWN, || {
        // Without an origin to talk to, this command fails before it contacts one.
        let args = ["fetch", "--porcelain", "--negotiate-only"];
        let asked = run_in_holder(holder, args, "fetch --porcelain", LOCAL_DEADLINE)?;
        Ok(asked.status.code())
    })
}

/// Returns the options that `known` decides, whether git knows those of a
/// report. When it holds no answer, `ask` gives the exit code of git, and
/// `known` keeps the answer. A failure of `ask` leaves none. Another fetch waits
/// for the answer in place of asking too.
fn known_options(
    known: &Mutex<Option<bool>>,
    ask: impl FnOnce() -> Result<Option<i32>, Error>,
) -> Result<&'static [&'static str], Error> {
    // BASE-50: the holder writes the whole answer in one step after git gave it,
    // so a poisoned lock holds the whole answer or none.
    let mut known = known.lock().unwrap_or_else(PoisonError::into_inner);
    let knows = match *known {
        Some(knows) => knows,
        None => ask()? != Some(UNKNOWN_OPTION),
    };
    *known = Some(knows);
    drop(known);
    Ok(if knows { REPORT } else { QUIET })
}

/// Returns the references that the origin holds, each under the name that it has
/// in the repository, as `printed` reports them, the output of a fetch with
/// `options`, of which mxv kept `most` bytes. It returns `None` when those ask
/// for no report.
///
/// # Errors
///
/// Returns a sentence when the report can lack a line.
pub(super) fn read(
    options: &[&str],
    printed: &str,
    most: u64,
) -> Result<Option<Vec<Held>>, String> {
    if is_cut(printed, most) {
        return Err(format!(
            "the report of git on the references of the origin has {most} bytes or more, which is the most that mxv reads"
        ));
    }
    // Each line holds a flag of one character, the commit before the fetch, the
    // commit at the origin and the name in the repository. A name with the flag
    // `-` is gone from the origin.
    let line = |line: &str| {
        let mut fields = line.get(2..)?.splitn(3, ' ').skip(1);
        let (object, name) = (fields.next()?, fields.next()?);
        (!line.starts_with('-')).then(|| Held {
            object: object.to_owned(),
            name: name.to_owned(),
        })
    };
    let reports = options.contains(&"--porcelain");
    Ok(reports.then(|| printed.lines().filter_map(line).collect()))
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::{Held, QUIET, REPORT, known_options, read};
    use crate::error::Error;

    const MOST: u64 = 1024;

    #[test]
    fn a_report_names_each_reference_of_the_origin_with_its_commit() {
        let printed = "\
  aa bb refs/heads/main
= cc cc refs/heads/fix
+ dd ee refs/heads/moved
* 00 ff refs/heads/a b
- aa 00 refs/heads/gone
cut
";
        let held = |object: &str, name: &str| Held {
            object: object.to_owned(),
            name: format!("refs/heads/{name}"),
        };
        assert_eq!(
            read(REPORT, printed, MOST),
            Ok(Some(vec![
                held("bb", "main"),
                held("cc", "fix"),
                held("ee", "moved"),
                held("ff", "a b"),
            ]))
        );
        assert_eq!(read(QUIET, "", MOST), Ok(None));
    }

    #[test]
    fn a_report_that_reaches_the_most_bytes_is_refused() {
        let printed = "= cc cc refs/heads/main\n";
        let most = u64::try_from(printed.len()).unwrap();
        for (most, refused) in [(most + 1, false), (most, true), (most - 1, true)] {
            assert_eq!(read(REPORT, printed, most).is_err(), refused, "{most}");
        }
    }

    #[test]
    fn only_the_exit_code_of_an_unknown_option_makes_a_fetch_without_a_report() {
        for (code, options) in [
            (Some(129), QUIET),
            (Some(128), REPORT),
            (Some(0), REPORT),
            (None, REPORT),
        ] {
            let known = Mutex::new(None);
            assert_eq!(known_options(&known, || Ok(code)).unwrap(), options);
            // The answer stays, so git is asked no second time.
            let again = known_options(&known, || panic!("asked again"));
            assert_eq!(again.unwrap(), options, "{code:?}");
        }
    }

    #[test]
    fn a_question_that_fails_gives_its_failure_and_no_answer_for_the_next_fetch() {
        let known = Mutex::new(None);
        let failed = known_options(&known, || {
            Err(Error::NoOrigin {
                repository: "/srv/app".into(),
            })
        });
        assert!(matches!(failed, Err(Error::NoOrigin { .. })), "{failed:?}");
        assert_eq!(known_options(&known, || Ok(Some(128))).unwrap(), REPORT);
    }
}
