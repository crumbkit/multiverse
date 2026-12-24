//! The verb `needs`, which prints what each checkout needs from other
//! repositories and what it provides to them.
//!
//! For each directory, mxv finds the git checkout that holds it, reads the
//! origin key of its `origin` remote, and reads the `[needs.*]` and
//! `[provides.*]` tables of its `mxv.toml` and the starmap files of its
//! processes through the multiverse library, which holds the one parser of
//! those tables. It reads no workspace record, starts nothing, writes
//! nothing and reads no value of any variable, so no variable value,
//! secret reference or password of an origin URL reaches its output.
//!
//! A contract, a socket path and the name of a unit, a port or a route
//! are the facts its rows print. Their checks refuse a scheme, a ':', an
//! '@', a '?', a '#' and a space, so a secret reference or a URL with a
//! password is refused and not printed, but a token typed where such a
//! name belongs, made only of the characters the name takes, is printed,
//! because a character check cannot tell it from a name. The same holds
//! for the program of a process that phase's "could not start" message
//! names when `mxv up` cannot find it.

use std::fmt;
use std::path::{Component, Path, PathBuf};
use std::process::ExitCode;

use clap::Args;
use crumbkit::{Batch, Children, Code, Document, Failure, Recovery, Row, Run};
use multiverse::in_quotes;
use multiverse::needs::{self, Holder, Need, NeedVariable, Provider, Refusal, RefusalCode};
use multiverse::{
    Backend as _, Error, Git, MANIFEST_FILE, Manifest, RepoOrigin, RepoUrlError, Unrunnable,
};
use schemars::JsonSchema;
use serde::Serialize;

use crate::environment::Environment;
use crate::failures::MxvFailure;
use crate::failures::origin::repository_origin_recovery;
use crate::failures::steps::retry_after;
use crate::run_failures::RunFailure;

pub(crate) mod met;
#[cfg(test)]
mod tests;

/// The code of a directory that is missing or outside any git checkout.
pub const NEEDS_NOT_A_CHECKOUT: Code = Code::from_spelling("mxv::needs::not_a_checkout");
/// The code of a checkout whose `origin` remote is missing or names no
/// hosted repository.
pub const NEEDS_NO_ORIGIN: Code = Code::from_spelling("mxv::needs::no_origin");
/// The code of the warning of a top-level table that mxv ignores although
/// its name is close to one of mxv's own, such as `[need.x]`.
const IGNORED_TABLE: &str = "mxv::manifest::ignored_table";
/// The code of the warning of the `[deployed.*]` tables of a checkout's
/// own `mxv.toml`, which mxv ignores.
const DEPLOYED_IGNORED: &str = "mxv::deployed::ignored";

/// The arguments of `mxv needs`.
#[derive(Debug, Args)]
pub(crate) struct NeedsArgs {
    /// A directory inside a git checkout to read, given once for each checkout, which defaults to the current directory
    #[arg(
        long = "repo",
        value_name = "DIR",
        default_value = ".",
        action = clap::ArgAction::Append
    )]
    pub(crate) repos: Vec<String>,

    /// Read the checkouts of workspace NAME and say which checkout meets each need, and the URL each bound variable receives
    #[arg(short, long, value_name = "NAME", conflicts_with = "repos")]
    pub(crate) workspace: Option<String>,
}

/// The document that `mxv needs` prints.
pub(crate) const NEEDS: Document<Batch<NeedsRow, crumbkit::Error>> = Document::new(
    "mxv",
    "needs",
    1,
    "Each checkout's origin key, its needs with the starmap variables that bind each one, what a need's from can name in it, and each table that the parser refused, and a failure for each directory that mxv cannot read.",
);

/// A failure of `mxv needs` for one directory.
#[derive(Debug, Failure)]
pub(crate) enum NeedsFailure {
    /// The directory is missing or outside any git checkout.
    #[failure(
        code = NEEDS_NOT_A_CHECKOUT,
        hint = "pass --repo a directory inside a git checkout",
        field(dir = dir)
    )]
    NotACheckout {
        /// The directory, made absolute.
        dir: String,
    },
    /// The checkout has no `origin` remote, or its URL names no hosted
    /// repository, such as a path on this machine.
    #[failure(
        code = NEEDS_NO_ORIGIN,
        recovery = origin_missing(dir),
        field(dir = dir)
    )]
    NoOrigin {
        /// The checkout's top directory.
        dir: String,
    },
    /// The checkout's `origin` remote exists, but mxv refuses its URL, such
    /// as one with a query, or it names no hosted repository, such as a
    /// path on this machine.
    #[failure(
        code = NEEDS_NO_ORIGIN,
        recovery = origin_not_hosted(dir, *refusal),
        field(dir = dir)
    )]
    OriginNotHosted {
        /// The checkout's top directory.
        dir: String,
        /// Why mxv refuses the URL, or `None` for a URL that mxv reads but
        /// that names no hosted repository. It holds no part of the URL.
        refusal: Option<RepoUrlError>,
    },
}

/// Returns what to do about the checkout `dir`, which has no `origin`.
pub(crate) fn origin_missing(dir: &str) -> Recovery {
    retry_after(format!(
        "give the checkout an origin remote with a hosted URL, such as {}",
        crate::command::git_in(
            Path::new(dir),
            &[&"remote", &"add", &"origin"],
            EXAMPLE_URL,
            "remote add origin"
        )
    ))
}

/// Returns what to do about the `origin` of the checkout `dir`, which
/// exists, so the step changes it with `git remote set-url`.
pub(crate) fn origin_not_hosted(dir: &str, refusal: Option<RepoUrlError>) -> Recovery {
    match refusal {
        Some(refusal) => repository_origin_recovery(Path::new(dir), refusal),
        None => retry_after(format!(
            "set the checkout's origin to a hosted URL, such as with {}",
            crate::command::git_in(
                Path::new(dir),
                &[&"remote", &"set-url", &"origin"],
                EXAMPLE_URL,
                "remote set-url origin"
            )
        )),
    }
}

/// The hosted URL that the hints of [`origin_missing`] and
/// [`origin_not_hosted`] give as an example, after the command.
const EXAMPLE_URL: &str = "https://github.com/<owner>/<repository>";

impl fmt::Display for NeedsFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotACheckout { dir } => write!(
                formatter,
                "{} is missing or is outside any git checkout, so mxv reads no needs from it",
                in_quotes(dir)
            ),
            Self::OriginNotHosted {
                dir,
                refusal: Some(refusal),
            } => write!(
                formatter,
                "the origin of the checkout {} is a URL {refusal}, so mxv cannot give its origin key",
                in_quotes(dir)
            ),
            Self::NoOrigin { dir } | Self::OriginNotHosted { dir, refusal: None } => write!(
                formatter,
                "the checkout {} has no origin remote whose URL names a hosted repository, such as https://github.com/acme/app, so mxv cannot give its origin key",
                in_quotes(dir)
            ),
        }
    }
}

impl std::error::Error for NeedsFailure {}

/// One checkout, as `needs` prints it.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct NeedsRow {
    /// The directory as --repo gave it, made absolute.
    dir: String,
    /// The checkout's origin key, such as `github.com/acme/harness`: the
    /// host and path of its `origin` remote, with no scheme, user name,
    /// password or `.git`.
    origin: String,
    /// Each `[needs.<name>]` table of the checkout's `mxv.toml`, in name
    /// order.
    needs: Vec<NeedRow>,
    /// Each port, route, unit and socket that a need's `from` can name in
    /// this checkout.
    provides: Vec<ProvideRow>,
    /// Each `[needs.*]` or `[provides.*]` table that the parser refused,
    /// each top-level table that mxv ignores although its name is close to
    /// one of mxv's own, and the checkout's own `[deployed.*]` tables,
    /// which mxv ignores, in the order of their lines.
    warnings: Vec<WarningRow>,
}

/// One need of a checkout.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct NeedRow {
    /// The need's table name.
    pub(crate) name: String,
    /// The origin key of the repository that provides the need, or absent
    /// when a contract names the provider.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) repo: Option<String>,
    /// The contract that names the provider, or absent when a repository
    /// does.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) contract: Option<String>,
    /// The port, route, unit or socket of the provider that the need uses.
    pub(crate) from: String,
    /// The file of the table, relative to the checkout.
    file: String,
    /// The line, counted from 1, of the table's name.
    line: usize,
    /// Each provided variable of the starmap files of the checkout's
    /// processes whose bind names the need.
    variables: Vec<VariableRow>,
}

/// A provided variable whose bind names a need.
#[derive(Debug, Serialize, JsonSchema)]
struct VariableRow {
    /// The variable.
    name: String,
    /// The process whose starmap file declares the variable.
    unit: String,
    /// The starmap file, relative to the checkout.
    file: String,
    /// Whether the starmap file requires the variable in local mode.
    required: bool,
}

/// What a need's `from` can name.
#[derive(Clone, Copy, Debug, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum ProvideKind {
    /// A named port of the manifest.
    Port,
    /// A port that the proxy serves at a stable host name.
    Route,
    /// A process or container.
    Unit,
    /// A socket of a `[provides.<name>]` table.
    Socket,
}

/// One thing that a need's `from` can name in a checkout.
#[derive(Debug, Serialize, JsonSchema)]
struct ProvideRow {
    /// The port's, route's, unit's or socket's name.
    name: String,
    /// What it is.
    kind: ProvideKind,
    /// The unit that listens on the port or route, is the unit, or serves
    /// the socket, or absent for a port that no unit listens on.
    #[serde(skip_serializing_if = "Option::is_none")]
    unit: Option<String>,
    /// For a socket only: its path, relative to the checkout.
    #[serde(skip_serializing_if = "Option::is_none")]
    path: Option<String>,
    /// For a socket only: the file of its table, relative to the checkout.
    #[serde(skip_serializing_if = "Option::is_none")]
    file: Option<String>,
    /// For a socket only: the line, counted from 1, of its table's name.
    #[serde(skip_serializing_if = "Option::is_none")]
    line: Option<usize>,
}

/// A table that the parser refused or that mxv ignores.
#[derive(Clone, Debug, Serialize, JsonSchema)]
pub(crate) struct WarningRow {
    /// Why it was refused or ignored, such as `mxv::needs::service_keys`
    /// or `mxv::manifest::ignored_table`.
    pub(crate) code: String,
    /// The file of the table, relative to the checkout.
    pub(crate) file: String,
    /// The line, counted from 1, of the table's name, or null when the
    /// refusal has none.
    pub(crate) line: Option<usize>,
    /// What is wrong and how to fix it, in a sentence.
    pub(crate) message: String,
}

impl WarningRow {
    /// Returns the warning as one line that names its file, line and
    /// code, such as `mxv.toml:30: mxv::needs::moved: ...`.
    pub(crate) fn line_text(&self) -> String {
        let place = self.line.map_or_else(
            || in_quotes(&self.file),
            |line| format!("{}:{line}", in_quotes(&self.file)),
        );
        format!("{place}: {}: {}", self.code, self.message)
    }
}

impl NeedsRow {
    /// Returns one line for each warning, which starts with `warning:`
    /// and names the file and line.
    fn child_lines(&self) -> Vec<String> {
        self.warnings
            .iter()
            .map(|warning| format!("warning: {}", warning.line_text()))
            .collect()
    }
}

impl Row for NeedsRow {
    const COLUMNS: &'static [&'static str] = &["dir", "origin", "needs", "provides"];
    const CHILDREN: Option<Children<Self>> = Some(
        Children::field("warnings").lines(Self::child_lines).help(
            "one indented line under a checkout for each table of its mxv.toml that the parser refused or that mxv ignores, which starts with `warning:` and names the file, line and code.",
        ),
    );
    // A person copies the directory into the next command.
    const UNCUT_COLUMNS: &'static [&'static str] = &["dir"];
}

/// Prints the needs and provides of each directory of `args` in the format
/// that `output` chooses, or with `-w` what meets each need of a
/// workspace, and returns the exit code.
pub(crate) fn finish(output: Run, environment: &Environment, args: &NeedsArgs) -> ExitCode {
    if args.workspace.is_some() {
        return met::finish(output, environment, args);
    }
    crumbkit::finish(
        output,
        NEEDS,
        Ok::<_, crumbkit::Error>(needs(environment, args)),
    )
}

/// Returns the needs and provides of each directory of `args`, in the
/// order given, with a failure for each one that mxv cannot read.
pub(crate) fn needs(
    environment: &Environment,
    args: &NeedsArgs,
) -> Batch<NeedsRow, crumbkit::Error> {
    // Each failure's key is the directory made absolute, as each row's dir
    // is, so a reader joins failures and rows by the same text.
    let dirs: Vec<PathBuf> = args
        .repos
        .iter()
        .map(|given| absolute(environment.current_dir(), Path::new(given)))
        .collect();
    let keys: Vec<String> = dirs.iter().map(|dir| dir.display().to_string()).collect();
    let mut batch = Batch::new(&["needs"], "repos", &keys);
    for dir in &dirs {
        batch.push(row(dir));
    }
    batch
}

/// Why mxv cannot name the service of a directory: the directory is not
/// in a checkout, or the checkout's origin names no hosted repository.
#[derive(Debug)]
pub(crate) enum Unnamed {
    /// The directory is missing or outside any git checkout.
    NotACheckout,
    /// The checkout, whose top directory this is, has no `origin` remote.
    NoOrigin(PathBuf),
    /// The `origin` of the checkout, whose top directory this is, names no
    /// hosted repository, with mxv's reason for refusing its URL, or
    /// `None` when mxv reads the URL but it names no hosted repository.
    OriginNotHosted(PathBuf, Option<RepoUrlError>),
    /// git failed.
    Failed(crumbkit::Error),
}

/// A git checkout with the origin key of its `origin` remote.
#[derive(Debug)]
pub(crate) struct Named {
    /// The checkout's top directory.
    pub(crate) root: PathBuf,
    /// The origin key, such as `github.com/acme/harness`.
    pub(crate) origin: String,
}

/// Returns the checkout that holds the directory `dir` and its origin key.
pub(crate) fn named(dir: &Path) -> Result<Named, Unnamed> {
    let repository = match Git.repository(dir) {
        Ok(repository) => repository,
        Err(Error::RepositoryNotFound { .. }) => return Err(Unnamed::NotACheckout),
        Err(Error::NoOrigin { repository }) => return Err(Unnamed::NoOrigin(repository)),
        Err(error) => return Err(Unnamed::Failed(MxvFailure::from(error).into())),
    };
    let root = repository.root;
    // A repository whose origin mxv refuses, such as one with a query,
    // has no origin key either.
    let url = match Git.origin_url(&root) {
        Ok(url) => url,
        Err(Error::OriginRefused { refusal, .. }) => {
            return Err(Unnamed::OriginNotHosted(root, Some(refusal)));
        }
        Err(error) => return Err(Unnamed::Failed(MxvFailure::from(error).into())),
    };
    match RepoOrigin::parse(&url.url().to_string())
        .ok()
        .and_then(|origin| origin.origin_key())
    {
        Some(origin) => Ok(Named { root, origin }),
        None => Err(Unnamed::OriginNotHosted(root, None)),
    }
}

/// Returns the warnings of the manifest `manifest`, whose text is `text`,
/// that no table's parser gives: each top-level table that mxv ignores
/// although its name is close to one of mxv's own, and the checkout's own
/// `[deployed.*]` tables, in the order of their lines.
pub(crate) fn manifest_warnings(text: &str, manifest: &Manifest) -> Vec<WarningRow> {
    let mut warnings: Vec<WarningRow> = multiverse::ignored_tables(text)
        .into_iter()
        .map(|table| WarningRow {
            code: IGNORED_TABLE.to_owned(),
            file: MANIFEST_FILE.to_owned(),
            line: Some(table.line),
            message: table.message,
        })
        .collect();
    // Only the workspace manifest marks a provider as deployed, so mxv up
    // ignores these tables of a checkout's own file. The warning names no
    // folder, because a folder can hold any text but a `/`.
    if let Some(first) = manifest
        .deployed
        .values()
        .min_by_key(|deployed| deployed.line)
    {
        warnings.push(WarningRow {
            code: DEPLOYED_IGNORED.to_owned(),
            file: MANIFEST_FILE.to_owned(),
            line: Some(first.line),
            message: "mxv ignores the [deployed.*] tables of a checkout's own mxv.toml, because only the workspace manifest marks a provider as deployed".to_owned(),
        });
    }
    warnings.sort_by_key(|warning| warning.line);
    warnings
}

/// Returns the row of the directory `dir`, which is absolute.
fn row(dir: &Path) -> Result<NeedsRow, crumbkit::Error> {
    let shown = dir.display().to_string();
    let Named { root, origin } = named(dir).map_err(|unnamed| match unnamed {
        Unnamed::NotACheckout => NeedsFailure::NotACheckout { dir: shown.clone() }.into(),
        Unnamed::NoOrigin(root) => NeedsFailure::NoOrigin {
            dir: root.display().to_string(),
        }
        .into(),
        Unnamed::OriginNotHosted(root, refusal) => NeedsFailure::OriginNotHosted {
            dir: root.display().to_string(),
            refusal,
        }
        .into(),
        Unnamed::Failed(error) => error,
    })?;
    let mut row = NeedsRow {
        dir: shown.clone(),
        origin,
        needs: Vec::new(),
        provides: Vec::new(),
        warnings: Vec::new(),
    };
    let Some(manifest) = Manifest::read(&root).map_err(RunFailure::manifest)? else {
        return Ok(row);
    };
    let text = Manifest::read_text(&root.join(MANIFEST_FILE))
        .map_err(RunFailure::manifest)?
        .unwrap_or_default();
    let parsed = needs::parse(&text, &|unit| manifest.unit(unit).is_some());
    let bound = needs::need_variables(&manifest, &root)
        .map_err(|unrunnable| starmap_invalid(&shown, unrunnable))?;
    row.warnings = parsed.refusals.iter().map(warning).collect();
    row.warnings.extend(manifest_warnings(&text, &manifest));
    for need in &parsed.declared.needs {
        match need_row(need, &bound) {
            Ok(need) => row.needs.push(need),
            Err(refused) => row.warnings.push(refused),
        }
    }
    row.warnings.sort_by_key(|warning| warning.line);
    row.provides = provides_of(&manifest);
    Ok(row)
}

/// Returns the row of `need`, with the variables of `bound` whose bind
/// names it, or the warning that leaves it out of the document when its
/// provider has no origin key or contract to print, so each need of the
/// document names its provider with exactly one of repo and contract.
pub(crate) fn need_row(need: &Need, bound: &[NeedVariable]) -> Result<NeedRow, WarningRow> {
    let refused = |message: String| WarningRow {
        code: RefusalCode::Invalid.as_str().to_owned(),
        file: MANIFEST_FILE.to_owned(),
        line: Some(need.line),
        message,
    };
    let (repo, contract) = match &need.provider {
        Provider::Repo(origin) => {
            let key = origin.origin_key().ok_or_else(|| {
                refused(format!(
                    "the key repo of the need `{}` names no hosted repository's origin key, because it is a path on this machine, has a scheme other than ssh, git, http or https, or has a query, a fragment, a credential, a ';' or a '%' in its path; name the provider's hosted repository, such as github.com/acme/dispatcher",
                    need.name
                ))
            })?;
            (Some(key), None)
        }
        Provider::Contract(contract) => (None, Some(contract.clone())),
        _ => {
            return Err(refused(format!(
                "the need `{}` names its provider in a way that this mxv cannot print; update mxv",
                need.name
            )));
        }
    };
    Ok(NeedRow {
        name: need.name.clone(),
        repo,
        contract,
        from: need.from.clone(),
        file: MANIFEST_FILE.to_owned(),
        line: need.line,
        variables: variables_of(bound, &need.name),
    })
}

/// Returns the failure of a starmap file that `need_variables` refused,
/// read for the directory `dir`.
pub(crate) fn starmap_invalid(dir: &str, unrunnable: Unrunnable) -> RunFailure {
    RunFailure::Unrunnable {
        kind: Box::new(unrunnable.kind),
        workspace: dir.to_owned(),
        unit: unrunnable.unit,
        message: unrunnable.message,
    }
}

/// Returns the variables of `bound` whose bind names the need `name`.
fn variables_of(bound: &[NeedVariable], name: &str) -> Vec<VariableRow> {
    bound
        .iter()
        .filter(|variable| variable.need == name)
        .map(|variable| VariableRow {
            name: variable.variable.clone(),
            unit: variable.unit.clone(),
            file: variable.file.display().to_string(),
            required: variable.required,
        })
        .collect()
}

/// Returns what a need's `from` can name in `manifest`: each port in the
/// order declared, each route, each unit in name order and each socket in
/// name order.
fn provides_of(manifest: &Manifest) -> Vec<ProvideRow> {
    let plain = |name: &str, kind, unit: Option<String>| ProvideRow {
        name: name.to_owned(),
        kind,
        unit,
        path: None,
        file: None,
        line: None,
    };
    let mut provides: Vec<ProvideRow> = manifest
        .ports
        .iter()
        .map(|port| plain(port, ProvideKind::Port, manifest.listener_of(port)))
        .chain(
            manifest
                .routes
                .iter()
                .map(|route| plain(route, ProvideKind::Route, manifest.listener_of(route))),
        )
        .collect();
    let mut units: Vec<_> = manifest
        .processes
        .keys()
        .chain(manifest.containers.keys())
        .collect();
    units.sort();
    provides.extend(
        units
            .into_iter()
            .map(|unit| plain(unit.as_str(), ProvideKind::Unit, Some(unit.to_string()))),
    );
    if let Some(declared) = manifest.needs.get(&Holder::Workspace) {
        provides.extend(declared.provides.iter().map(|socket| ProvideRow {
            name: socket.name.clone(),
            kind: ProvideKind::Socket,
            unit: Some(socket.unit.clone()),
            path: Some(socket.path.display().to_string()),
            file: Some(MANIFEST_FILE.to_owned()),
            line: Some(socket.line),
        }));
    }
    provides
}

/// Returns the warning of a table that the parser refused.
pub(crate) fn warning(refusal: &Refusal) -> WarningRow {
    WarningRow {
        code: refusal.code.as_str().to_owned(),
        file: MANIFEST_FILE.to_owned(),
        line: refusal.line,
        message: refusal.message.clone(),
    }
}

/// Returns `given` made absolute against `current`, with each `.` left out
/// and each `..` taking off the name before it, or `given` itself when it
/// is relative and there is no current directory.
pub(crate) fn absolute(current: Option<&Path>, given: &Path) -> PathBuf {
    let joined = match current {
        Some(current) if given.is_relative() => current.join(given),
        _ => given.to_path_buf(),
    };
    let mut dir = PathBuf::new();
    for component in joined.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                dir.pop();
            }
            Component::Prefix(_) | Component::RootDir | Component::Normal(_) => {
                dir.push(component);
            }
        }
    }
    dir
}
