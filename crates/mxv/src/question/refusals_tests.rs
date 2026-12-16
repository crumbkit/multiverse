//! The list of every refusal that mxv builds, with a mark on each field
//! that no repository, branch, file name or archive entry can control.
//!
//! [`refusals`] builds each variant with a hostile text in every field that
//! has no mark, and the test fails when the message, a cause or a hint
//! shows that text raw. The macro writes each variant and each field out,
//! so a variant or a field that someone adds does not compile until the
//! list names it. A second test reads the sources for a failure type that
//! the list does not name.

use std::fs;
use std::path::Path;

use crumbkit::{Failure, Recovery};
use multiverse::{RepoUrlError, UnrunnableKind, Waited};

use crate::archive::failure::{ArchiveFailure, Finisher, Holder};
use crate::definition::DefinitionFailure;
use crate::exec::ExecFailure;
use crate::failures::MxvFailure;
use crate::needed::{SharedFolder, Unreachable};
use crate::needs::NeedsFailure;
use crate::preflight::ApprovalsBusy;
use crate::proxy::ProxyFailure;
use crate::run::TaskFailure;
use crate::run_failures::{GrantCall, GrantFailure, RevokeFailure, RunFailure};

/// A text that forges a line, hides a character and reverses the rest.
const HOSTILE: &str = "/x\nhelp: y\u{2028}z\u{200b}\u{202e}/w";

/// The failure types that the list cannot build. `RemoveUnfinished` names
/// the workspace, mxv's own paths and an error of the library.
/// `FailedAfterDeletion` escapes its directory, and then shows a failure
/// of this list.
const ELSEWHERE: [&str; 2] = ["RemoveUnfinished", "FailedAfterDeletion"];

/// Returns the text of a field that a repository can control.
fn hostile<T: From<&'static str>>() -> T {
    HOSTILE.into()
}

/// Returns the text of a field that holds a name that mxv checked, such as
/// a workspace, a unit or a port, or that mxv made itself.
fn own<T: From<&'static str>>() -> T {
    "own".into()
}

/// Returns a value that holds no text of a repository: a number, a flag,
/// or a value that the library alone can build, which other tests cover.
fn none<T: Default>() -> T {
    T::default()
}

/// Builds one failure of each struct and each variant, with [`hostile`] in
/// each field that has no value here. A variant after a `;` holds a value
/// that only the library can build, so it is named and not built. The
/// library or phase writes the message of `Unrunnable`.
macro_rules! refusals {
    (structs { $($record:ident { $($part:ident $(= $given:expr)?),* })* } $($type:ident {
        $($variant:ident { $($field:tt $(= $value:expr)?),* })*
        $(; $opaque:ident { $($skipped:tt),* })*
    })*) => {{
        $(let _: fn(&$type) = |failure| match failure {
            $($type::$variant { $($field: _),* } => {})*
            $($type::$opaque { $($skipped: _),* } => {})*
        };)*
        let built: Vec<Box<dyn Failure>> = vec![
            $(Box::new($record { $($part: refusals!(@ $($given)?)),* }),)*
            $($(Box::new($type::$variant { $($field: refusals!(@ $($value)?)),* }),)*)*
        ];
        (built, vec![$(stringify!($record),)* $(stringify!($type)),*])
    }};
    (@) => { hostile() };
    (@ $value:expr) => { $value };
}

/// Returns each refusal of the list, and the names of the types that the
/// list holds.
fn refusals() -> (Vec<Box<dyn Failure>>, Vec<&'static str>) {
    let url = RepoUrlError::Query;
    refusals! {
        structs {
            Unreachable { origin, consumer = own(), need = own(), reason }
            SharedFolder { folder, first, second } ApprovalsBusy { path }
        }
        MxvFailure {
            NotFound { name = own() } Replaced { name = own(), id = own() } Creating { name = own() }
            Exists { name = own() } Worktrees { name = own() } RepairChanged { name = own() }
            RestoreChanged { name = own() } Changed { name = own(), allow = none() }
            BadName { name, reason = "a b".parse::<multiverse::WorkspaceName>().unwrap_err() }
            Dirty { name = own(), changes = vec![hostile()], allow = none() }
            IgnoredFiles { name = own(), paths = vec![hostile()], warnings = vec![hostile()], allow = none() }
            ManifestDisposable { name = own(), paths = vec![hostile()], allow = none() }
            RemoveInUse { name = own(), reason, allow = none() }
            StrayCommits { name = own(), path, commits = 1, allow = none() }
            Unpushed { name = own(), path, commits = 1, fetched_ago = none(), allow = none() }
            Stashed { name = own(), path, stashes = 1, allow = none() }
            Locked { name = own(), repository, path, reason, allow = none() } DirectoryTaken { path }
            Unowned { name = own(), path } BranchExists { repository, branch }
            FolderTaken { repository, folder } BadFolder { folder, reason } OriginRefused { refusal = url }
            CheckoutNotFound { name = own(), checkout, checkouts = vec![hostile()] }
            ManifestNeeded { name = own(), manifest, folder } Incomplete { name = own(), folder, repository }
            ExistingFolderInvalid { name = own(), folder, reason } ResumeBlocked { name = own(), path, reason }
            NoHome {} RelativeRoot { value } BadConfig { path, line = Some(1), reason } NoLimit { path }
            ConfigUnreadable { path, source = std::io::Error::other("own") }
            PartlyCleaned { name = own(), path, deleted = vec![hostile()], failed = vec![hostile()], freed = 1 }
            ; Library { 0 }
        }
        RunFailure {
            NotCurrent {} ManifestMissing { checkout, workspace } UnknownProcess { workspace = own(), process }
            BuildFailed { workspace = own(), process = own(), code = Some(1), signal = none() }
            BuildUnstartable { workspace = own(), process = own(), reason }
            BuildTimedOut { workspace = own(), process = own(), seconds = 1 }
            PortTaken { workspace = own(), process = own(), port = own(), number = 1, holders = vec![own()] }
            UnknownPort { workspace = own(), port }
            Exited { workspace = own(), process = own(), code = Some(1), signal = none(), log = none() }
            NotReady { workspace = own(), process = own(), waited = Box::new(Waited::Log { pattern: hostile() }), seconds = 1, log = none() }
            ForeignListener { workspace = own(), process = own(), port = own(), number = 1, pid = none(), log = none() }
            DetachedListener { workspace = own(), process = own(), port = own(), number = 1, pid = 1, log = none() }
            Unstoppable { process = own(), pid = 1, unverified = true, not_started = vec![own()] }
            Running { workspace = own(), processes = vec![own()] }
            Unrunnable { kind = Box::new(UnrunnableKind::Plan), workspace = own(), unit = Some(own()), message = own() }
            PermissionsNotGranted { workspace = own(), repository, paths = vec![hostile()], asks = vec![hostile()], declined = false }
            StillNeeded { workspace = own(), unit = own(), by = vec![own()], unknown = vec![own()] }
            Volumes { workspace = own(), volumes = vec![own()], allow = none() } ; Manifest { 0 }
            ; VolumeRenamed { workspace, volumes } ; Secret { workspace, failure }
        }
        ArchiveFailure {
            NotFound { name = own() } NameTaken { name = own(), holder = Holder::Archived }
            SourceChanged { name = own(), folder = own(), differences = vec![hostile()] }
            RestoreMirrorMissing { name = own(), checkouts = none() } MirrorMissing { folder = own(), mirror }
            Unkeepable { name = own(), items = none() } InUse { name = own(), reason }
            Unusable { folder = own(), reason } Unfinished { name = own(), finisher = Finisher::Repair }
            PinsGone { name = own() } WorkspaceRemoved { name = own() }
            RenameUnfinished { name = own(), other = own() }
            ManifestDisposable { name = own(), paths = vec![hostile()] }
            RecordTooLarge { name = own(), bytes = 2, most = 1 }
            VolumesInUse { name = own(), workspace = own() } Changed { name = own() }
            WorkspaceChanged { name = own() } RestoreNotFound { name = own() }
            RestoreUnfinished { name = own(), finisher = Finisher::Archive }
            RestoreNameTaken { name = own(), path, record = false }
            BranchMoved { name = own(), folder = own(), branch, pinned = own(), tip = own() }
            CommitMissing { name = own(), folder = own(), commit = own() }
            RootFileChanged { name = own(), path } IgnoredDamaged { name = own(), paths = vec![hostile()] }
            IgnoredTaken { name = own(), paths = vec![hostile()] }
            HostHookMissing { name = own(), owner = own() }
            OriginRefused { name = own(), folder = own(), refusal = url }
        }
        GrantFailure {
            NeedsPerson { repositories = vec![hostile()], call = GrantCall::All }
            Declined { repositories = vec![hostile()], call = GrantCall::All }
            Busy { granted = vec![hostile()], left = vec![hostile()], path, call = GrantCall::All }
        }
        RevokeFailure { Busy { revoked = vec![hostile()], left = vec![hostile()], path, workspaces = vec![own()] } }
        NeedsFailure { NotACheckout { dir } NoOrigin { dir } OriginNotHosted { dir, refusal = none() } }
        DefinitionFailure {
            NotACheckout { dir } NoOrigin { dir } OriginNotHosted { dir, refusal = Some(url) }
            UnknownUnit { unit, declared = Some(vec![hostile()]), repo = none() }
            Incomplete { causes = vec![hostile()], tables = 1, binds = 1 }
        }
        TaskFailure {
            Unknown { workspace = own(), task, names = vec![hostile()], mise_unasked = true }
            Ambiguous { workspace = own(), task, checkouts = vec![own()] } JsonRefused {}
        }
        ExecFailure {
            NotRunning { workspace = own(), process = own() }
            Unstartable { workspace = own(), process = own(), reason }
            UnstartableInWorkspace { workspace = own(), reason }
            SandboxedTerminal { workspace = own(), process = own() } JsonRefused {}
        }
        ProxyFailure {
            TrustNeedsPerson { 0 = &["proxy", "trust"] } CheckFailed { failing = 1, total = 2 }
            TrustFailed { ended = own() } ; Library { 0 }
        }
    }
}

#[test]
fn no_refusal_shows_a_text_that_a_repository_controls_without_its_escapes() {
    let mut raw = Vec::new();
    for failure in refusals().0 {
        let mut texts = failure.causes();
        texts.push(failure.to_string());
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
        let parts = ["x\n", "\u{2028}", "\u{200b}", "\u{202e}"];
        texts.retain(|text| parts.iter().any(|part| text.contains(part)));
        raw.extend(texts);
    }
    assert!(raw.is_empty(), "pass each text through printable: {raw:#?}");
}

#[expect(
    clippy::disallowed_methods,
    reason = "the test reads the sources of this crate"
)]
/// Adds each failure type that a source file below `dir` declares to
/// `types`.
fn declared(dir: &Path, types: &mut Vec<String>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            declared(&path, types);
        } else if !path.ends_with("tests.rs") {
            let text = fs::read_to_string(&path).unwrap();
            let mut words = text.split_whitespace();
            while let Some(word) = words.next() {
                let before_name = match word {
                    "Failure" => words.next().filter(|word| *word == "for"),
                    "Failure)]" => words.find(|word| ["enum", "struct"].contains(word)),
                    _ => None,
                };
                types.extend(before_name.and_then(|_| words.next()).map(str::to_owned));
            }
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
    types.sort();
    listed.sort_unstable();
    assert_eq!(types, listed);
}
