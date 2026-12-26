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

use std::path::{Component, Path, PathBuf};
use std::process::ExitCode;

use clap::Args;
use crumbkit::{Batch, Document, Run};
use multiverse::needs::{self, Holder, Need, NeedVariable, Provider, Refusal, RefusalCode};
use multiverse::{
    Backend as _, Error, Git, MANIFEST_FILE, Manifest, RepoOrigin, RepoUrlError, Unrunnable,
};

use crate::environment::Environment;
use crate::failures::MxvFailure;
use crate::run_failures::RunFailure;

mod failure;
pub(crate) mod met;
mod row;
#[cfg(test)]
mod tests;

pub use self::failure::{NEEDS_NO_ORIGIN, NEEDS_NOT_A_CHECKOUT};
pub(crate) use self::failure::{NeedsFailure, origin_missing, origin_not_hosted};
pub(crate) use self::row::{NeedRow, NeedsRow, WarningRow};
use self::row::{ProvideKind, ProvideRow, VariableRow};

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
    RunFailure::unrunnable(dir.to_owned(), unrunnable)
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
