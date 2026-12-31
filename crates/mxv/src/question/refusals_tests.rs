//! The list of every refusal that mxv builds, with a mark on each field
//! that no repository, branch, file name or archive entry can control.
//!
//! [`refusals`] builds each variant with an unusual text in every field that
//! has no mark, and the test fails when the message, a cause or a hint
//! shows that text raw. The macro writes each variant and each field out,
//! so a variant or a field that someone adds does not compile until the
//! list names it. A second test reads the sources for a failure type that
//! the list does not name.
//!
//! A mark names the type that checks the field's value before mxv builds
//! the refusal, as in `name: WorkspaceName`, and [`checked`] fails for a
//! type that accepts an unusual text. A field whose value no type checks
//! gets no mark, and the refusal escapes it.

use std::fs;
use std::path::Path;

use crumbkit::{Failure, Recovery};
use multiverse::phase::StartedBy;
use multiverse::phase::{AppName, PortName, WorkspaceId, WorkspaceName};
use multiverse::{
    Files, HeldBy, HeldCommit, HeldCommits, HostName, RepoUrlError, Unread, UnrunnableKind, Waited,
};

use super::steps_tests::every;
use crate::archive::failure::{ArchiveFailure, Finisher, Holder, Occupant, PinHolder};
use crate::command::testing::given;
use crate::definition::DefinitionFailure;
use crate::exec::ExecFailure;
use crate::failures::committed::tests::given_listed;
use crate::failures::committed::{ListedFolder, NoTable};
use crate::failures::start::StartFailure;
use crate::failures::start::tests::{given_new, named};
use crate::failures::{MxvFailure, Unpushed};
use crate::grants::Asked;
use crate::needed::failures::{NeededFolder, SharedFolder, Unreachable};
use crate::needs::NeedsFailure;
use crate::preflight::ApprovalsBusy;
use crate::proxy::ProxyFailure;
use crate::run::{SharedTask, TaskFailure};
use crate::run_failures::{
    Asking, GrantCall, GrantFailure, Lacking, Partly, RevokeFailure, Revokee, RunFailure,
    Unfinished,
};
use crate::source::SourceFailure;

/// A name with a line feed, a line separator, two format characters, a
/// quotation mark and a backtick.
pub(super) const UNUSUAL: &str = "/x\ny\u{2028}z\u{200b}\u{202e}q\"r`s /w";

/// A text that mxv, git, docker or the operating system writes as a sentence,
/// with the same characters. No quotation marks stand around a sentence, and the
/// library puts them around each name in one of its own.
pub(super) const SENTENCE: &str = "x\ny\u{2028}z\u{200b}\u{202e}w";

/// Returns a workspace whose approval a revoke is of.
fn revokee() -> Revokee {
    Revokee {
        name: UNUSUAL.to_owned(),
        workspace: true,
    }
}

/// The parts of [`UNUSUAL`] that no refusal may show. A message may hold a
/// line feed of its own, so the first part holds the character before it.
const RAW: [&str; 4] = ["x\n", "\u{2028}", "\u{200b}", "\u{202e}"];

/// The parts of a name in [`UNUSUAL`] that a refusal shows only with their
/// escapes.
const UNQUOTED: [&str; 2] = ["r`s", "q\"r"];

/// The failure types that the list cannot build. `RemoveUnfinished` names
/// the workspace, mxv's own paths and an error of the library, and
/// steps_tests.rs reads its steps.
/// `FailedAfterDeletion` escapes its directory, and then shows a failure
/// of this list. `Told` shows a failure of this list, and the walk of
/// safe_tests.rs reads the steps that it gives each one.
const ELSEWHERE: [&str; 3] = ["RemoveUnfinished", "FailedAfterDeletion", "Told"];

/// Returns the text of a field that a repository can control.
fn unusual<T: From<&'static str>>() -> T {
    UNUSUAL.into()
}

/// Returns the text of a field that holds a whole sentence.
fn told<T: From<&'static str>>() -> T {
    SENTENCE.into()
}

/// Returns a name that the type `Name` accepts, for a field whose value
/// passed the check of that type. It fails when the type accepts a part of
/// [`UNUSUAL`], because such a type cannot vouch for a field.
fn checked<Name: TryFrom<String>>() -> String {
    for part in RAW {
        assert!(
            Name::try_from(format!("a{part}b")).is_err(),
            "{} accepts {part:?}, so it marks no field",
            std::any::type_name::<Name>()
        );
    }
    let name = "own".to_owned();
    assert!(Name::try_from(name.clone()).is_ok());
    name
}

/// Returns the text of a field that git or the operating system writes.
/// `by` says who writes it and what it is.
fn made(by: &'static str) -> String {
    by.to_owned()
}

/// Returns the commits that a clone, a submodule and a repository hold, with
/// [`UNUSUAL`] as each text of a repository.
fn held() -> Vec<HeldCommits> {
    let by = [HeldBy::Checkout, HeldBy::Submodule, HeldBy::Repository];
    let of = |by| HeldCommits {
        by,
        path: unusual(),
        files: Files::Present,
        dir: unusual(),
        commits: vec![HeldCommit {
            commit: made("0123"),
            holder: Some(format!("refs/heads/{UNUSUAL}")),
        }],
        remote: Some(unusual()),
    };
    by.map(of).into()
}

/// Returns a value that holds no text of a repository: a number, a flag,
/// or a value that the library alone can build, which other tests cover.
fn none<T: Default>() -> T {
    T::default()
}

/// Builds one failure of each struct and each variant, with [`unusual`] in
/// each field that has no type and no value here. A variant after a `;`
/// holds a value of the library that changes its steps, so
/// steps_tests.rs builds each of those values, and this list names it. The
/// library or phase writes the message of `Unrunnable`.
macro_rules! refusals {
    (structs { $($record:ident { $($part:ident $(: $by:ty)? $(= $given:expr)?),* })* } $($type:ident {
        $($variant:ident { $($field:tt $(: $name:ty)? $(= $value:expr)?),* })*
        $(; $opaque:ident { $($skipped:tt),* })*
    })*) => {{
        $(let _: fn(&$type) = |failure| match failure {
            $($type::$variant { $($field: _),* } => {})*
            $($type::$opaque { $($skipped: _),* } => {})*
        };)*
        let built: Vec<Box<dyn Failure>> = vec![
            $(Box::new($record { $($part: refusals!(@ $(: $by)? $($given)?)),* }),)*
            $($(Box::new($type::$variant { $($field: refusals!(@ $(: $name)? $($value)?)),* }),)*)*
        ];
        (built, vec![$(stringify!($record),)* $(stringify!($type)),*])
    }};
    (@) => { unusual() };
    (@ : $name:ty) => { checked::<$name>() };
    (@ $value:expr) => { $value };
}

/// Returns each refusal of the list, and the names of the types that the
/// list holds.
pub(super) fn refusals() -> (Vec<Box<dyn Failure>>, Vec<&'static str>) {
    let url = RepoUrlError::Query;
    refusals! {
        structs {
            Unreachable { origin, consumer, need, reason = told(), address_unknown = false, given = given(&["--needed"]) }
            SharedFolder { folder, first, second, repo = Some(unusual()), given = given(&["--needed"]) } ApprovalsBusy { path, workspace: WorkspaceName }
            Unfinished { error = MxvFailure::NotFound { name: checked::<WorkspaceName>() }, granted = vec![unusual()], left = vec![unusual()], first = Partly { permissions: true, secrets: true } }
            StartFailure { index = 0, origin = none(), reason = named(UNUSUAL), given = given_new(&["--repo", UNUSUAL]) }
            NoTable { origin, commit = made("0123"), empty = false, given = given_listed(&[UNUSUAL], &[]) }
            ListedFolder { refused = MxvFailure::BadFolder { folder: unusual(), reason: told() }, index = 0, given = given_listed(&[UNUSUAL], &[]) }
            SharedTask { workspace: WorkspaceName, task, call = Box::new(crate::run_failures::tests::call(&[UNUSUAL, UNUSUAL])), checkouts = vec![unusual()] }
        }
        MxvFailure {
            NotFound { name: WorkspaceName } Replaced { name: WorkspaceName, id: WorkspaceId } Creating { name: WorkspaceName }
            Exists { name: WorkspaceName } Worktrees { name: WorkspaceName } RepairChanged { name: WorkspaceName }
            RestoreChanged { name: WorkspaceName, given = none() } Changed { name: WorkspaceName }
            BadName { name, reason = "a b".parse::<multiverse::WorkspaceName>().unwrap_err() }
            Dirty { name: WorkspaceName, changes = vec![unusual()], uncounted_submodule = false, flags = none(), archives = Some(vec![unusual()]) }
            IgnoredFiles { name: WorkspaceName, paths = vec![unusual()], warnings = vec![told()], flags = none(), archives = Some(Vec::new()) }
            ManifestDisposable { name: WorkspaceName, paths = vec![unusual()], flags = none() }
            RemoveInUse { name: WorkspaceName, reason = told(), flags = none() }
            StrayCommits { name: WorkspaceName, path, gone = false, commits = 1, flags = none() }
            Unpushed { name: WorkspaceName, path, work = Box::new(Unpushed { in_worktree: false, commits: 1, held: held(), worktrees: vec![unusual()], unread: vec![Unread::Submodule, Unread::Repository(unusual()), Unread::SubmoduleOwnGitDir(unusual()), Unread::SubmoduleElsewhere(unusual()), Unread::SubmoduleReplaced { path: unusual(), kept: unusual::<String>().into() }], fetched_ago: None }), flags = none(), archives = Some(Vec::new()) }
            Stashed { name: WorkspaceName, path, stashes = 1, flags = none(), archives = Some(Vec::new()) }
            Locked { name: WorkspaceName, repository, path, gone = false, reason } DirectoryTaken { path }
            Unowned { name: WorkspaceName, path } BranchExists { repository, branch }
            FolderTaken { repository, folder } BadFolder { folder, reason = told() } OriginRefused { refusal = url }
            CheckoutNotFound { name: WorkspaceName, checkout, checkouts = vec![unusual()] }
            ManifestNeeded { name: WorkspaceName, manifest, folder, given = Box::new(given(&["--repo", UNUSUAL])) } Incomplete { name: WorkspaceName, folder, repository, resume = none() }
            ExistingFolderInvalid { name: WorkspaceName, folder, reason = told() } ResumeBlocked { name: WorkspaceName, path, reason = told() }
            NoHome {} RelativeRoot { value } BadConfig { path, line = Some(1), unknown_key = true, reason = told() } NoLimit { path, idle = none(), disposable = none() }
            ConfigUnreadable { path, source = std::io::Error::other("own") }
            PartlyCleaned { name: WorkspaceName, path, deleted = vec![unusual()], failed = vec![unusual()], freed = 1 }
            ; Library { 0 }
        }
        RunFailure {
            NotCurrent {} ManifestMissing { checkout, workspace } UnknownProcess { workspace: WorkspaceName, process }
            BuildFailed { workspace: WorkspaceName, process: AppName, code = Some(1), signal = none() }
            BuildUnstartable { workspace: WorkspaceName, process: AppName, reason = told() }
            BuildTimedOut { workspace: WorkspaceName, process: AppName, seconds = 1 }
            PortTaken { workspace: WorkspaceName, process: AppName, port: PortName, number = 1, holders = vec![checked::<AppName>()] }
            UnknownPort { workspace: WorkspaceName, port }
            Exited { workspace: WorkspaceName, process: AppName, code = Some(1), signal = none(), log = none(), started_by = StartedBy::EarlierOperation }
            NotReady { workspace: WorkspaceName, process: AppName, waited = Box::new(Waited::Log { pattern: unusual() }), seconds = 1, log = none(), started_by = StartedBy::EarlierOperation, needed_by = vec![checked::<AppName>()] }
            ForeignListener { workspace: WorkspaceName, process: AppName, port: PortName, number = 1, pid = none(), log = none(), started_by = StartedBy::EarlierOperation, needed_by = vec![checked::<AppName>()] }
            DetachedListener { workspace: WorkspaceName, process: AppName, port: PortName, number = 1, pid = 1, log = none() }
            Unstoppable { process: AppName, pid = 1, unverified = true, not_started = vec![checked::<AppName>()] }
            Running { workspace: WorkspaceName, processes = vec![checked::<AppName>()] }
            Unrunnable { kind = Box::new(UnrunnableKind::Plan), workspace, unit = Some(unusual()), message = "the library".to_owned(), mise_task = None, now = false }
            PermissionsNotGranted { workspace: WorkspaceName, asking = vec![Asking { name: unusual(), paths: vec![unusual()], workspace: false }, Asking { name: unusual(), paths: Vec::new(), workspace: true }], lacking = Box::new(Lacking { lines: vec![told()], asks: vec![told()], secrets: vec![told()] }), declined = false, units = vec![checked::<AppName>()], restart = false, now = false }
            StillNeeded { workspace: WorkspaceName, unit: AppName, by = vec![checked::<AppName>()], unknown = vec![checked::<AppName>()] }
            Volumes { workspace: WorkspaceName, volumes = vec![unusual()], flags = none() } ; Manifest { error, workspace }
            ; VolumeRenamed { workspace, volumes, given } ; Secret { workspace, failure }
        }
        ArchiveFailure {
            NotFound { name: WorkspaceName } NameTaken { name: WorkspaceName, holder = Holder::Partly(unusual()) }
            SourceChanged { name: WorkspaceName, folder, differences = vec![told()], given = none() }
            RestoreMirrorMissing { name: WorkspaceName, checkouts = none(), given = none() } MirrorMissing { folder, mirror, repo = Some(unusual()), name: WorkspaceName, given = none() }
            Unkeepable { name: WorkspaceName, items = none(), manifest = vec![unusual()], given = none() } InUse { name: WorkspaceName, reason = told(), given = none() }
            Unusable { folder, reason = told(), name: WorkspaceName, repairs = none(), given = none() } Unfinished { name: WorkspaceName, finisher = Finisher::Repair, lost = vec![unusual()] }
            PinsGone { name: WorkspaceName, lost = vec![unusual()], given = none() } WorkspaceRemoved { name: WorkspaceName }
            RenameUnfinished { name: WorkspaceName, other: WorkspaceName }
            RecordTooLarge { name: WorkspaceName, bytes = 2, most = 1, largest = Some(unusual()), given = none() }
            VolumesInUse { name: WorkspaceName, workspace: WorkspaceName, given = none() } Changed { name: WorkspaceName, given = none() }
            ExpiryChanged { name: WorkspaceName }
            WorkspaceChanged { name: WorkspaceName, given = none() } RestoreNotFound { name: WorkspaceName }
            RestoreUnfinished { name: WorkspaceName, finisher = Finisher::Archive, lost = none() }
            RestoreNameTaken { name: WorkspaceName, path, occupant = Occupant::Partly(unusual()), given = none() }
            BranchMoved { name: WorkspaceName, folder, branch, pinned = made("git's commit id"), tip = made("git's commit id"), repository, given = none() }
            CommitMissing { name: WorkspaceName, folder, commit = made("git's commit id"), holder = PinHolder::Repository(unusual()), given = none() }
            RootFileChanged { name: WorkspaceName, path, copy, given = none() } IgnoredDamaged { name: WorkspaceName, paths = vec![unusual()], tar, given = none() }
            IgnoredTaken { name: WorkspaceName, paths = vec![unusual()], given = none() }
            HostHookMissing { name: WorkspaceName, owner: HostName } RepositoryGone { name: WorkspaceName, path, given = none() }
            OriginRefused { name: WorkspaceName, folder, refusal = url, record, given = none() }
        }
        GrantFailure {
            NeedsPerson { repositories = vec![unusual()], asked = Asked::Both, call = GrantCall::All }
            Declined { repositories = vec![unusual()], asked = Asked::Secrets, call = GrantCall::All }
            Busy { granted = vec![unusual()], left = vec![unusual()], first = Partly { permissions: true, secrets: true }, path, call = GrantCall::All }
        }
        NeededFolder {
            Checkout { repository, repo = Some(unusual()), folder, given = given(&["--needed"]) }
            Path { repository, repo = Some(unusual()), folder, given = given(&["--needed"]) }
            Invalid { repository, repo = Some(unusual()), folder, reason = told(), given = given(&["--needed"]) }
        }
        RevokeFailure { Busy { revoked = vec![unusual()], left = vec![unusual()], path, workspaces = vec![checked::<WorkspaceName>()] } Unfinished { error = Box::new(MxvFailure::NotFound { name: checked::<WorkspaceName>() }), others = vec![MxvFailure::BadFolder { folder: unusual(), reason: told() }], revoked = vec![revokee()], left = vec![revokee()], workspaces = vec![checked::<WorkspaceName>()] } }
        NeedsFailure { NotACheckout { dir } NoOrigin { dir } OriginNotHosted { dir, refusal = none() } }
        DefinitionFailure {
            NotACheckout { dir } NoOrigin { dir } OriginNotHosted { dir, refusal = Some(url) }
            UnknownUnit { unit, declared = Some(vec![unusual()]), repo = none() }
            Incomplete { causes = vec![told()], tables = 1, binds = 1 }
        }
        SourceFailure { InsideCheckout { dir, checkout } InsideState { dir } Replaced { dir } OuterUnknown { dir, problem = told() } }
        TaskFailure {
            Unknown { workspace: WorkspaceName, task, names = vec![unusual()], mise_unasked = true }
            JsonRefused {} ; Ambiguous { 0 }
        }
        ExecFailure {
            NotRunning { workspace: WorkspaceName, process }
            Unstartable { workspace: WorkspaceName, process, reason = told() }
            UnstartableInWorkspace { workspace: WorkspaceName, reason = told() }
            SandboxedTerminal { workspace: WorkspaceName, process: AppName } JsonRefused {}
        }
        ProxyFailure {
            TrustNeedsPerson { 0 = &["proxy", "trust"] } CheckFailed { failing = 1, total = 2 }
            TrustFailed { ended = made("the exit status of caddy") } NotRunning {}
            ForwardNeedsPerson { 0 = &["proxy", "forward", "install"] } ForwardUnsupported {}
            ForwardHelperMissing { 0 = &["proxy", "forward", "install"] }
            ForwardFailed { ended = made("the exit status of sudo"), words = &["proxy", "forward", "install"] }
            ; Library { 0, 1 }
        }
    }
}

#[test]
fn no_refusal_shows_a_text_that_a_repository_controls_without_its_escapes() {
    let mut raw = Vec::new();
    for failure in every() {
        let mut texts = failure.causes();
        texts.push(failure.to_string());
        let sources = std::iter::successors(failure.source(), |error| error.source());
        texts.extend(sources.map(ToString::to_string));
        let mut steps = failure.alternatives();
        steps.push(failure.recovery());
        texts.extend(steps.into_iter().filter_map(|step| match step {
            Recovery::Hint(text) | Recovery::After { repair: text, .. } => Some(text),
            Recovery::Run(_)
            | Recovery::Terminal(_)
            | Recovery::Program { .. }
            | Recovery::Retry
            | Recovery::None { .. }
            | _ => None,
        }));
        texts.retain(|text| {
            let mut parts = RAW.iter().chain(&UNQUOTED);
            parts.any(|part| text.contains(part))
        });
        raw.extend(texts);
    }
    raw.sort();
    raw.dedup();
    assert!(
        raw.is_empty(),
        "pass each name through in_quotes, and each other text through printable: {raw:#?}"
    );
}

#[test]
#[should_panic(expected = "so it marks no field")]
fn a_type_that_accepts_an_unusual_text_marks_no_field() {
    checked::<String>();
}

/// Reports whether `name`, as a derive or an impl spells it, is the trait
/// `Failure`, such as `crumbkit::Failure`.
fn is_failure(name: &str) -> bool {
    name.trim().rsplit("::").next() == Some("Failure")
}

/// Adds each failure type that a source file below `dir` declares to
/// `types`.
#[expect(
    clippy::disallowed_methods,
    reason = "the test reads the sources of this crate"
)]
fn declared(dir: &Path, types: &mut Vec<String>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            declared(&path, types);
        } else if !path.to_string_lossy().ends_with("tests.rs") {
            let text = fs::read_to_string(&path).unwrap();
            types.extend(text.split("derive(").skip(1).filter_map(|rest| {
                let (traits, item) = rest.split_once(')')?;
                let mut words = item.split_whitespace();
                words.find(|word| ["enum", "struct"].contains(word))?;
                let derived = traits.split(',').any(is_failure);
                words.next().filter(|_| derived).map(str::to_owned)
            }));
            let words: Vec<&str> = text.split_whitespace().collect();
            types.extend(words.windows(3).filter_map(|words| match words {
                [name, "for", item] if is_failure(name) => Some((*item).to_owned()),
                _ => None,
            }));
        }
    }
}

#[test]
fn the_list_names_every_failure_type_of_mxv() {
    let mut types = Vec::new();
    declared(
        Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/src")),
        &mut types,
    );
    let mut listed = refusals().1;
    listed.extend(ELSEWHERE);
    let found = |name: &&str| types.iter().any(|item| item == name);
    let unread: Vec<_> = listed.iter().filter(|name| !found(name)).collect();
    assert!(unread.is_empty(), "this test cannot find {unread:?}");
    types.retain(|name| !listed.contains(&name.as_str()));
    assert!(
        types.is_empty(),
        "add {types:?} to `refusals!`, with each variant and field"
    );
}
