//! The check of every next step of every refusal that mxv builds.
//!
//! crumbkit-test follows the steps of the failures that a command line
//! provokes in its fixture. The other failures need a real state, such as a
//! docker daemon that does not answer, so this module reads the steps of
//! each value in the list of [`refusals`] and in [`library`]. Each call
//! renders against mxv's command tree, and its line parses once each
//! placeholder holds a word. No advice names a command of mxv, because a
//! command belongs in a typed call, and no advice says to run something
//! again, because `Then::Retry` says it.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::time::Duration;

use clap::{CommandFactory as _, Parser as _};
use crumbkit::{Call, Failure, Recovery, RenderCall as _, Then};
use multiverse::{Error, HostName, OtherFiles, RepoUrl, RepoUrlError, SshRefusal};

use super::refusals_tests::{HOSTILE, refusals};
use crate::cli::Cli;
use crate::failures::{CODES, MxvFailure, unfinished};

/// A hint that stays a hint, because no command takes the step.
struct Hint {
    /// The codes whose steps hold it.
    codes: &'static [&'static str],
    /// The words that it starts with.
    starts: &'static str,
    /// Why no command takes the step.
    _why: &'static str,
}

/// Returns the hint of `codes` that starts with `starts`, which no command
/// takes for the reason `why`.
const fn hint(codes: &'static [&'static str], starts: &'static str, why: &'static str) -> Hint {
    Hint {
        codes,
        starts,
        _why: why,
    }
}

/// Every hint that stays a hint.
const HINTS: &[Hint] = &[
    hint(
        &["mxv::directory::taken", "mxv::branch::exists"],
        "choose another name for the workspace",
        "only the caller knows the name",
    ),
    hint(
        &["mxv::workspace::bad_name"],
        "use 1 to 64 letters",
        "only the caller knows the name",
    ),
    hint(
        &["mxv::checkout::invalid_name"],
        "give the checkout a folder",
        "only the caller knows the folder",
    ),
    hint(
        &["mxv::checkout::name_taken"],
        "give the checkout of",
        "only the caller knows the folder",
    ),
    hint(
        &["mxv::origin::refused"],
        "give the URL without",
        "the refused value can hold a credential, so no step repeats it",
    ),
    hint(
        &["mxv::repository::not_found"],
        "pass --repo the path",
        "only the caller knows the repository",
    ),
    hint(
        &[
            "mxv::needs::not_a_checkout",
            "mxv::definition::not_a_checkout",
        ],
        "pass --repo a directory",
        "only the caller knows the directory",
    ),
    hint(
        &["mxv::template::invalid", "mxv::template::ambiguous"],
        "pass `--manifest <FILE>`",
        "only the caller knows the file",
    ),
    hint(
        &["mxv::manifest::untrusted"],
        "read ",
        "a person decides whether to trust the file",
    ),
    hint(
        &["mxv::record::newer"],
        "upgrade mxv",
        "no command of mxv upgrades it",
    ),
    hint(
        &["mxv::process::unsupported_os"],
        "run mxv on a version",
        "no command changes the operating system",
    ),
    hint(
        &["mxv::workspace::other_host"],
        "the program whose host profile",
        "another program owns the workspace",
    ),
    hint(
        &["mxv::restore::host_hook_missing"],
        "restore own with the program",
        "another program owns the archive",
    ),
    hint(
        &[
            "mxv::workspace::transition_refused",
            "mxv::workspace::mismatched_checkout",
            "mxv::workspace::wrong_lock",
            "mxv::workspace::host_mismatch",
            // The failures of another program's archive hook share the code
            // of a file that mxv cannot write.
            "mxv::file::unwritable",
        ],
        "this is a defect of mxv",
        "a person reports a defect",
    ),
    hint(
        &["crumbkit::cli::usage"],
        "run the command without --json",
        "the failure does not hold the caller's words",
    ),
];

/// The codes whose steps are still to be typed, by the commands that fail
/// with them. A change that types the steps of a code takes it off the
/// list: the test fails while the list names a code whose steps all pass.
///
/// The list of [`refusals`] builds one kind of `Unrunnable` and leaves out
/// the variants that only the library can build, so a change that types
/// their steps adds them there first.
const UNTYPED: &[(&str, &[&str])] = &[
    (
        "archive, restore and remove --archived",
        &[
            "mxv::archive::changed",
            "mxv::archive::checkout_unusable",
            "mxv::archive::in_use",
            "mxv::archive::mirror_missing",
            "mxv::archive::name_taken",
            "mxv::archive::origin_refused",
            "mxv::archive::pins_gone",
            "mxv::archive::record_too_large",
            "mxv::archive::rename_unfinished",
            "mxv::archive::source_changed",
            "mxv::archive::unfinished",
            "mxv::archive::unkeepable",
            "mxv::archive::volumes_in_use",
            "mxv::archive::workspace_removed",
            "mxv::restore::branch_moved",
            "mxv::restore::commit_missing",
            "mxv::restore::ignored_damaged",
            "mxv::restore::ignored_taken",
            "mxv::restore::mirror_missing",
            "mxv::restore::name_taken",
            "mxv::restore::root_file_changed",
            "mxv::restore::unfinished",
        ],
    ),
    (
        "up, run, exec and a removal that keeps volumes",
        &[
            "mxv::build::failed",
            "mxv::build::timed_out",
            "mxv::build::unstartable",
            "mxv::exec::sandboxed_terminal",
            "mxv::exec::unstartable",
            "mxv::manifest::not_found",
            "mxv::manifest::unrunnable",
            "mxv::process::detached_listener",
            "mxv::process::exited",
            "mxv::process::foreign_listener",
            "mxv::process::not_ready",
            "mxv::process::unstoppable",
            "mxv::workspace::volumes",
        ],
    ),
    (
        "preflight, whose lock shares its code with the workspace's",
        &["mxv::workspace::busy"],
    ),
    (
        "proxy",
        &[
            "mxv::proxy::check_failed",
            "mxv::proxy::forward_failed",
            "mxv::proxy::forward_helper_missing",
            "mxv::proxy::forward_unsupported",
        ],
    ),
];

/// The codes that offer the same command with no repair before it. Each
/// clears without the caller, or the next run reads the new state, so an
/// agent that follows the step does not loop.
const RETRIED: &[&str] = &[
    // Another command holds the lock, and releases it.
    "mxv::grants::busy",
    "mxv::mirror::locked",
    "mxv::workspace::busy",
    // mxv removed the mirror's record, so the next run fetches it.
    "mxv::mirror::fetch_failed",
    // The next run reads the workspace that is there now.
    "mxv::workspace::not_found",
    "mxv::workspace::state_changed",
];

/// Returns [`HOSTILE`] as the value of a field.
fn text<T: From<&'static str>>() -> T {
    HOSTILE.into()
}

/// Returns an error of the operating system.
fn denied() -> io::Error {
    io::Error::other("denied")
}

/// Returns each technical failure of the library as mxv prints it, with
/// [`HOSTILE`] in its text fields.
pub(super) fn library() -> Vec<Box<dyn Failure>> {
    errors()
        .into_iter()
        .map(|error| Box::new(MxvFailure::from(error)) as Box<dyn Failure>)
        .collect()
}

/// Returns an error of each variant of the library's `Error`, and one for
/// each value that changes its steps.
fn errors() -> Vec<Error> {
    let mut errors = sources();
    errors.extend(machine());
    errors.extend(hosted());
    errors
}

/// Returns each error of the values and files that a host keeps, which mxv
/// never reaches, because it keeps none.
fn hosted() -> Vec<Error> {
    let name = || "own".parse().unwrap();
    vec![
        Error::HostDataTooLarge {
            name: name(),
            values: 1,
            bytes: 1,
        },
        Error::HostHookFailed {
            name: name(),
            message: text(),
        },
        Error::HostFileUnkeepable {
            name: name(),
            path: text(),
        },
        Error::HostFilesTooMany {
            name: name(),
            count: 1,
        },
        Error::HostFileTooLarge {
            name: name(),
            path: text(),
            bytes: 1,
        },
        Error::HostFilesTooLarge {
            name: name(),
            bytes: 1,
        },
    ]
}

/// Returns each error of a repository, an origin, a template or docker.
fn sources() -> Vec<Error> {
    let origin = || Box::new(RepoUrl::parse("https://example.invalid/acme/app").unwrap());
    let ssh = |refusal| Error::SshRefused {
        remote: origin(),
        login: text(),
        port: Some(2222),
        refusal,
        message: text(),
    };
    let fetch = |record_removed| Error::MirrorFetchFailed {
        origin: origin(),
        mirror: text(),
        message: text(),
        record_removed,
    };
    vec![
        Error::RepositoryNotFound { path: text() },
        Error::NoOrigin { repository: text() },
        Error::OriginRefused {
            repository: text(),
            refusal: RepoUrlError::Query,
        },
        Error::EmptyOrigin { repository: text() },
        Error::NoDefaultBranch { repository: text() },
        Error::OriginNoBranch {
            origin: origin(),
            mirror: text(),
        },
        Error::ProgramMissing {
            program: "git",
            source: denied(),
        },
        Error::CommandFailed {
            operation: "fetch",
            dir: text(),
            code: Some(1),
            message: text(),
        },
        Error::TimedOut {
            operation: "fetch",
            dir: text(),
            deadline: Duration::from_secs(1),
        },
        Error::MirrorBusy { mirror: text() },
        fetch(true),
        fetch(false),
        ssh(SshRefusal::AuthenticationFailed),
        ssh(SshRefusal::HostKeyUnverified),
        ssh(SshRefusal::HostKeyChanged),
        Error::TemplateInvalid {
            path: text(),
            message: text(),
        },
        Error::TemplateAmbiguous {
            origin: text(),
            templates: vec![text()],
        },
        Error::ManifestUntrusted {
            path: text(),
            reason: text(),
        },
        Error::DockerMissing { source: denied() },
        Error::DockerComposeMissing {
            message: text(),
            docker_line: None,
        },
        Error::DockerNoAddressPool {
            message: text(),
            docker_line: None,
        },
        Error::DockerUnavailable {
            message: text(),
            docker_line: None,
        },
        Error::DockerFailed {
            operation: "pull".to_owned(),
            container: None,
            message: text(),
            docker_line: None,
        },
        Error::DockerForeign {
            kind: "volume",
            name: text(),
        },
    ]
}

/// Returns each error of a record, a file, a lock, a process or phase.
fn machine() -> Vec<Error> {
    let name = || "own".parse().unwrap();
    let host = || HostName::new("own").unwrap();
    let state = || multiverse::WorkspaceState::Live;
    vec![
        Error::StateUnreadable {
            path: text(),
            source: denied(),
        },
        Error::Unwritable {
            path: text(),
            source: denied(),
        },
        Error::CorruptRecord {
            path: text(),
            source: serde_json::from_str::<u8>("x").unwrap_err(),
        },
        Error::Inaccessible {
            path: text(),
            source: denied(),
        },
        Error::MismatchedRecord {
            path: text(),
            name: text(),
        },
        Error::RecordMissing { name: name() },
        Error::StateChanged { name: name() },
        Error::TransitionRefused {
            name: name(),
            from: state(),
            to: state(),
        },
        Error::MismatchedCheckout {
            name: name(),
            folder: text(),
        },
        Error::WrongLock {
            locked: name(),
            acted_on: name(),
        },
        Error::HostMismatch {
            workspaces: host(),
            archives: host(),
        },
        Error::OtherHost {
            workspace: name(),
            owner: host(),
        },
        Error::ArchiveUnfinished {
            name: name(),
            readable: true,
        },
        Error::ArchiveUnfinished {
            name: name(),
            readable: false,
        },
        Error::NewerRecord {
            path: text(),
            version: 9,
        },
        Error::ProcessUnstartable {
            process: text(),
            source: denied(),
        },
        Error::ProcessTable { message: text() },
        Error::UnsupportedOs { message: text() },
        Error::Busy { path: text() },
        Error::GrantsBusy { path: text() },
        Error::KeychainRefused {
            service: "own".to_owned(),
            reason: text(),
        },
        Error::DatedNamesTaken {
            name: name(),
            last: "own-99".to_owned(),
        },
        Error::StoppedRestoreHoldsOtherFiles {
            name: name(),
            path: text(),
            found: OtherFiles::Entries(vec![text()]),
        },
        Error::StoppedRestoreHoldsOtherFiles {
            name: name(),
            path: text(),
            found: OtherFiles::Link,
        },
        Error::NoFreePort { source: denied() },
        Error::Phase {
            code: "phase::own",
            message: text(),
        },
    ]
}

/// Returns the code of `failure` as mxv prints it.
fn code_of(failure: &dyn Failure) -> String {
    let code = failure.code();
    format!("{}::{}::{}", code.component(), code.area(), code.reason())
}

/// Returns the steps of `failure`, its recovery first.
fn steps_of(failure: &dyn Failure) -> Vec<Recovery> {
    let mut steps = vec![failure.recovery()];
    steps.extend(failure.alternatives());
    steps
}

/// Returns the words of `line`, which crumbkit's `quote` wrote: a part
/// between single quotes stands as it is, and `\` stands before a quote or
/// a backslash outside them.
fn split(line: &str) -> Vec<String> {
    let mut words = vec![String::new()];
    let mut quoted = false;
    let mut characters = line.chars();
    while let Some(character) = characters.next() {
        match character {
            '\'' => quoted = !quoted,
            ' ' if !quoted => words.push(String::new()),
            '\\' if !quoted => words.last_mut().unwrap().extend(characters.next()),
            other => words.last_mut().unwrap().push(other),
        }
    }
    words
}

/// Returns why `call` does not run: it names a command or an argument that
/// mxv does not have, or mxv's parser refuses its line with the word `own`
/// in place of each placeholder.
fn refused(call: &Call) -> Option<String> {
    let line = match call.render(&mut Cli::command()) {
        Ok(line) => line,
        Err(error) => return Some(format!("{call:?} does not render: {error}")),
    };
    let words = split(&line).into_iter().map(|word| {
        if word.starts_with('<') && word.trim_end_matches('.').ends_with('>') {
            "own".to_owned()
        } else {
            word
        }
    });
    let error = Cli::try_parse_from(words).err()?;
    Some(format!("mxv refuses `{line}`: {error}"))
}

/// Returns what is wrong with the advice `text`: it names a command of mxv,
/// or says to run something again.
fn untyped(text: &str) -> Option<String> {
    let bare = |word: &str| {
        word.trim_matches(|character: char| {
            !(character.is_alphanumeric() || character == '-' || character == '_')
        })
        .to_owned()
    };
    let words: Vec<String> = text.split_whitespace().map(bare).collect();
    let root = Cli::command();
    let command = words
        .windows(2)
        .find(|pair| pair[0] == "mxv" && root.find_subcommand(&pair[1]).is_some());
    if let Some(pair) = command {
        return Some(format!("`{}` is in the text {text:?}", pair.join(" ")));
    }
    words
        .contains(&"again".to_owned())
        .then(|| format!("the text {text:?} says `again`"))
}

/// What the test found in the steps of the failures of one code.
#[derive(Debug, Default)]
struct Found {
    /// What is wrong with a step.
    faults: Vec<String>,
    /// Each step that is a hint.
    hints: Vec<String>,
}

impl Found {
    /// Reads `step`.
    fn read(&mut self, step: Recovery) {
        let (text, then) = match step {
            Recovery::Hint(text) => {
                self.hints.push(text.clone());
                (Some(text), None)
            }
            Recovery::After { repair, then } => (Some(repair), Some(then)),
            Recovery::Run(call) => (None, Some(Then::Run(call))),
            Recovery::Terminal(call) => (None, Some(Then::Terminal(call))),
            Recovery::Program { .. } | Recovery::Retry => (None, None),
            other @ (Recovery::None { .. } | _) => {
                self.faults.push(format!("{other:?} gives no step"));
                (None, None)
            }
        };
        self.faults.extend(text.as_deref().and_then(untyped));
        if let Some(Then::Run(call) | Then::Terminal(call)) = then {
            self.faults.extend(refused(&call));
        }
    }
}

/// Returns what the steps of each code hold, by the code.
fn found() -> BTreeMap<String, Found> {
    let mut found: BTreeMap<String, Found> = BTreeMap::new();
    for failure in refusals().0.into_iter().chain(library()) {
        let entry = found.entry(code_of(&*failure)).or_default();
        for step in steps_of(&*failure) {
            entry.read(step);
        }
    }
    found
}

#[test]
fn every_step_of_every_refusal_is_a_command_that_mxv_takes_or_a_listed_hint() {
    let untyped: BTreeSet<&str> = UNTYPED
        .iter()
        .flat_map(|(_, codes)| codes.iter().copied())
        .collect();
    let listed: BTreeSet<(&str, &str)> = HINTS
        .iter()
        .flat_map(|hint| hint.codes.iter().map(|code| (*code, hint.starts)))
        .collect();
    let (mut problems, mut late, mut used) = (Vec::new(), BTreeSet::new(), BTreeSet::new());
    for (code, found) in found() {
        let mut wrong = found.faults;
        for text in found.hints {
            let hint = listed
                .iter()
                .find(|(of, starts)| *of == code && text.starts_with(starts));
            match hint {
                Some(hint) => {
                    used.insert(*hint);
                }
                None => wrong.push(format!("the hint {text:?} is not in HINTS")),
            }
        }
        match untyped.get(code.as_str()) {
            Some(code) if !wrong.is_empty() => {
                late.insert(*code);
            }
            _ => problems.extend(wrong.into_iter().map(|wrong| format!("{code}: {wrong}"))),
        }
    }
    assert!(problems.is_empty(), "{problems:#?}");
    let typed: Vec<_> = untyped.difference(&late).collect();
    assert!(typed.is_empty(), "take {typed:?} off UNTYPED");
    let unused: Vec<_> = listed.difference(&used).collect();
    assert!(unused.is_empty(), "take {unused:?} off HINTS");
}

#[test]
fn only_a_failure_that_clears_by_itself_offers_the_same_command_with_no_repair() {
    let retried: BTreeSet<String> = refusals()
        .0
        .into_iter()
        .chain(library())
        .filter(|failure| steps_of(&**failure).contains(&Recovery::Retry))
        .map(|failure| code_of(&*failure))
        .collect();
    let expected: BTreeSet<String> = RETRIED.iter().map(|code| (*code).to_owned()).collect();
    assert_eq!(retried, expected);
}

#[test]
fn the_check_reads_a_step_of_every_code_of_the_workspace_verbs() {
    let read = found();
    let missing: Vec<String> = CODES
        .iter()
        // tests/workspaces.rs builds and follows the steps of a removal
        // that did not finish.
        .filter(|code| **code != unfinished::REMOVE_UNFINISHED)
        .map(|code| format!("{}::{}::{}", code.component(), code.area(), code.reason()))
        .filter(|code| !read.contains_key(code))
        .collect();
    assert!(
        missing.is_empty(),
        "add a failure of each code: {missing:?}"
    );
}

/// Returns the names of the variants of the enum `Error` that `source`
/// declares, each at the start of a line inside its braces.
fn variants(source: &str) -> BTreeSet<String> {
    let (_, body) = source.split_once("\npub enum Error {\n").unwrap();
    let (body, _) = body.split_once("\n}\n").unwrap();
    body.lines()
        .filter_map(|line| line.strip_prefix("    "))
        .filter(|line| line.starts_with(|first: char| first.is_ascii_uppercase()))
        .map(|line| {
            line.split(|character: char| !character.is_alphanumeric())
                .next()
                .unwrap()
                .to_owned()
        })
        .collect()
}

/// `Error` is non-exhaustive outside the library, so a match on it here
/// needs a wildcard arm and compiles without a new variant. The test reads
/// the declaration in its place, which rustfmt lays out with each variant
/// on a line of its own.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test reads the library's source"
)]
fn the_check_reads_an_error_of_every_variant_of_the_library() {
    let source = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../multiverse/src/error.rs"
    ))
    .unwrap();
    let read: BTreeSet<String> = errors()
        .iter()
        .map(|error| {
            let shown = format!("{error:?}");
            shown.split(' ').next().unwrap().to_owned()
        })
        .collect();
    assert_eq!(variants(&source), read, "list each variant in `errors`");
}

#[test]
fn a_variant_that_the_list_lacks_is_found_in_the_source() {
    let source = "\npub enum Error {\n    /// A.\n    One {\n        /// B.\n        path: u8,\n    },\n    Two(u8),\n    #[doc(hidden)]\n    Three,\n}\n";
    let names: Vec<String> = variants(source).into_iter().collect();
    assert_eq!(names, ["One", "Three", "Two"]);
}

#[test]
fn a_recovery_that_gives_no_step_is_a_fault() {
    let mut found = Found::default();
    found.read(Recovery::none("own"));
    assert_eq!(found.faults.len(), 1, "{found:?}");
}

#[test]
fn a_step_that_the_parser_refuses_or_that_hides_a_command_is_found() {
    let archive = Call::typed(vec!["archive".to_owned(), "own".to_owned()]);
    assert!(refused(&archive).is_some());
    assert!(refused(&Call::new(&["archive"]).value("workspace", "own")).is_none());
    assert!(refused(&Call::new(&["archive"]).value("name", "own")).is_some());
    assert!(refused(&Call::new(&["show"]).value("names", "Jane's \\ notes")).is_none());
    assert!(untyped("then run `mxv up -w own`").is_some());
    assert!(untyped("fix the file and run the command again").is_some());
    assert!(untyped("mxv replaces the file with a copy").is_none());
}
