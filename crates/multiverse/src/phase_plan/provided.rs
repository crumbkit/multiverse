//! The provided variables of a host process's starmap file: each variable
//! whose source is `provided` and whose bind's kind is `multiverse/port` or
//! `multiverse/url`.
//!
//! A bind names a unit with `process` or `app`: a unit of the process's own
//! checkout by its bare name, such as `app = "web"`, and a unit of another
//! checkout of the workspace as `<checkout>/<unit>`, such as
//! `{ provided = "multiverse/url", app = "catalogue/api" }`, where the
//! checkout is its folder in the workspace. A bare name that the own
//! checkout does not declare names a unit of the workspace's own manifest.
//! `port` may name one of that unit's ports by the name its own manifest
//! gives it. Without `port` it names the port the unit listens on. The
//! names stay the same whatever the workspace's other checkouts, because
//! [`Place`] turns them into the merged manifest's prefixed names. [`PortProvider`] gives the host port
//! that the workspace holds for that port. [`UrlProvider`] gives the URL of
//! the proxy's route of that port, or `http://127.0.0.1:<port>` when the
//! proxy serves no route of it.
//!
//! A bind can name a need in place of a unit, with `need` alone, such as
//! `{ provided = "multiverse/url", need = "dispatcher-http" }`. The need
//! is a `[needs.<name>]` table of the manifest file that declares the
//! process, which [`crate::needs`] parsed. Its `repo` chooses the checkout
//! whose mirror's key below the mirror directory is the origin's key, or,
//! for a worktree checkout, which has no mirror, the checkout whose folder
//! is the origin's last name. That worktree case is the only one where a
//! folder satisfies a need bind. Its `from` names a
//! port of that checkout, or a unit whose listen port the bind names. A
//! required bind to a need whose repository has no checkout is refused
//! with the repository's origin, and an optional one is left unset. Every
//! origin that reaches a message, a field or a recovery is redacted, so a
//! password in a need's URL never reaches mxv's output.
//!
//! A bind to a provider that the workspace manifest marks as deployed,
//! with a `[deployed.<folder>]` table that [`crate::manifest::deployed`]
//! describes, is met without a checkout: a bind that names
//! `<folder>/<unit>`, where the workspace has no checkout `<folder>`, and
//! a need bind whose repository the workspace has no checkout of and that
//! the table's `repo`, or else its folder, matches. [`UrlProvider`] gives
//! the URL of the consumer's own entry, or else the table's `url`. A bind
//! that reaches a deployed table that gives no URL for it is refused, and
//! so is a [`PortProvider`] bind to one, because a deployed provider has no
//! local port.
//!
//! The process's starmap file is the one its `starmap` key names, or
//! `<cwd>/starmap.toml` when the key is absent and that file exists. A
//! process with neither has no provided variables.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use starmap::{
    Bindings, Bound, Mode, Name, ProvidedRef, ProviderKind, Source, Spec, SpecError,
    SpecProblemKind, Unset,
};
use starmap_resolve::{
    Context, Places, Provider, ProviderError, ResolveProblem, check_binds, resolve,
};

use super::{
    CheckoutMirror, CheckoutOrigin, Inputs, ProvidedBind, ProxyUrls, RefusedBind, RefusedBinds,
    Unrunnable, UnrunnableKind, placed,
};
use crate::manifest::deployed::{Deployed, table_name};
use crate::manifest::{MANIFEST_FILE, Manifest, Process, ReadyCheck, StarmapFound, Unit};
use crate::mirror::RepoOrigin;
use crate::name::{quoted, quoted_path};
use crate::needs::{Holder, Known, Met, Need, ProvidedVariable, Provider as NeedProvider};
use crate::runs::ProcessNote;

#[cfg(test)]
mod tests;

/// The kind of a bind whose value is a host port.
pub(crate) const PORT_KIND: &str = "multiverse/port";

/// The kind of a bind whose value is a URL.
pub(crate) const URL_KIND: &str = "multiverse/url";

/// The name of the starmap file that a process without a `starmap` key
/// reads in its `cwd`.
const DEFAULT_FILE: &str = "starmap.toml";

/// How long the resolution of one process's provided variables may take.
/// No provider waits on anything, so it ends well within it.
const RESOLVE_WAIT: Duration = Duration::from_secs(5);

/// The qualifiers that a multiverse bind takes.
const QUALIFIERS: &[&str] = &["process", "app", "port", NEED];

/// The qualifier of a bind that names a need of the process's manifest
/// file in place of a unit and a port.
pub(crate) const NEED: &str = "need";

/// The value of `port` in the fields of a bind that names no port, which
/// asks for the port the unit listens on.
const LISTEN: &str = "listen";

/// What the two providers read: the workspace's merged manifest, its host
/// ports and the proxy's routes.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Neighbours<'a> {
    /// The workspace's merged manifest.
    manifest: &'a Manifest,
    /// The workspace's host ports, by port name.
    ports: &'a BTreeMap<String, u16>,
    /// The proxy's routes of the workspace.
    urls: &'a ProxyUrls,
    /// The checkouts of the workspace and the one that holds the process.
    place: &'a Place,
}

impl<'a> Neighbours<'a> {
    /// Returns what the providers of the process at `place` read from
    /// `inputs`.
    pub(crate) fn new(inputs: &'a Inputs<'a>, place: &'a Place) -> Self {
        Self {
            manifest: inputs.manifest,
            ports: inputs.ports,
            urls: &inputs.urls,
            place,
        }
    }

    /// Returns the deployed provider or the unit and port that the bind
    /// `reference` of the variable `variable` names.
    fn found(&self, variable: &Name, reference: &ProvidedRef) -> Result<Found, Unknown> {
        match deployed_target(self.place, variable, reference) {
            Some(deployed) => deployed.map(Found::Deployed),
            None => target(self.manifest, self.place, reference).map(Found::Local),
        }
    }

    /// Returns the host port of `target`.
    fn number(&self, target: &Target) -> Result<u16, ProviderError> {
        self.ports.get(&target.port).copied().ok_or_else(|| {
            ProviderError::new(format!(
                "the workspace holds no host port yet for {}; `mxv up` gives it one",
                port_phrase(&target.app, &target.shown)
            ))
        })
    }
}

/// The checkouts of a workspace, by name, and the one that holds a
/// process. A bind names a unit of the process's own checkout by its bare
/// name, and a unit of another checkout as `<checkout>/<unit>`. In a
/// workspace of several checkouts the merged manifest prefixes each
/// checkout's names, and the place turns a bind's names into merged ones.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Place {
    /// The names of the workspace's checkouts, their folders. It is empty
    /// when the plan does not know them.
    checkouts: Vec<String>,
    /// The checkout that holds the process, or `None` when the process
    /// runs from the workspace's own directory or the checkouts are not
    /// known.
    own: Option<String>,
    /// The needs of the manifest file that declares the process, which
    /// [`crate::needs::parse`] accepted.
    needs: Vec<Need>,
    /// The manifest file that declares the process's needs.
    needs_file: PathBuf,
    /// Each checkout of the workspace with its mirror, which a need's
    /// repository is matched against.
    origins: Vec<CheckoutOrigin>,
    /// The workspace manifest's deployed providers, by folder.
    deployed: BTreeMap<String, Deployed>,
    /// The keys that a deployed table's `consumers` name the process by:
    /// `<checkout>/<unit>` for a unit of a checkout, and its bare name for
    /// a unit of the workspace manifest.
    consumers: Vec<String>,
}

impl Place {
    /// Returns the place of the process `name` of `inputs`. The checkouts
    /// are every root but the last, which is the workspace's own
    /// directory, as [`super::roots`] lists them.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`placed`].
    fn of(inputs: &Inputs<'_>, name: &str, process: &Process) -> Result<Self, Unrunnable> {
        let (source, _) = placed(inputs, name, process)?;
        let roots = checkout_roots(inputs);
        let checkouts: Vec<String> = roots.iter().filter_map(|root| folder(root)).collect();
        let own_root = roots
            .iter()
            .find(|root| super::lexical(root) == super::lexical(&source));
        let own = own_root.and_then(|root| folder(root));
        let file_name = inputs.workspace_dir.map_or(MANIFEST_FILE, |(_, file)| file);
        let workspace_file = inputs.workspace_dir.map_or_else(
            || inputs.checkout.join(file_name),
            |(dir, file)| dir.join(file),
        );
        // A checkout's own file holds its needs under its folder, and the
        // workspace manifest's under the workspace. A workspace of one
        // checkout reads one of the two files, so a process of its
        // checkout reads the workspace's needs when its own file has none.
        let own_needs = own
            .as_ref()
            .and_then(|own| inputs.manifest.needs.get(&Holder::Checkout(own.clone())))
            .zip(own_root.map(|root| root.join(file_name)));
        let workspace_needs = || {
            (own.is_none() || checkouts.len() <= 1)
                .then(|| inputs.manifest.needs.get(&Holder::Workspace))
                .flatten()
                .map(|declared| (declared, workspace_file.clone()))
        };
        let (needs, needs_file) = match own_needs.or_else(workspace_needs) {
            Some((declared, file)) => (declared.needs.clone(), file),
            None => (
                Vec::new(),
                own_root.map_or_else(|| workspace_file.clone(), |root| root.join(file_name)),
            ),
        };
        let mut place = Self {
            checkouts,
            own,
            needs,
            needs_file,
            origins: inputs.origins.clone(),
            deployed: inputs.manifest.deployed.clone(),
            consumers: Vec::new(),
        };
        place.consumers = vec![match place.own.as_deref() {
            Some(own) => format!("{own}/{}", place.own_name(Some(own), name)),
            None => name.to_owned(),
        }];
        Ok(place)
    }

    /// Returns the deployed table that a need whose repository is
    /// `origin` reaches, when the workspace has no checkout of it.
    fn deployed_of(&self, origin: &RepoOrigin) -> Option<&Deployed> {
        if self.checkout_of(origin).is_some() {
            return None;
        }
        self.deployed
            .values()
            .find(|deployed| deployed.matches(origin))
    }

    /// Returns the deployed table of the folder `checkout`, when the
    /// workspace has no checkout of that folder.
    fn deployed_folder(&self, checkout: &str) -> Option<&Deployed> {
        if self.checkouts.iter().any(|known| known == checkout) {
            return None;
        }
        self.deployed.get(checkout)
    }

    /// Returns the folder of the checkout of `origin`: the checkout whose
    /// mirror's whole key below the mirror directory is the origin's key,
    /// or, for a worktree checkout, which has no mirror, the one whose
    /// folder is the origin's last name. The worktree is the only checkout
    /// whose folder satisfies a need, because it records no origin. A
    /// mirror whose key is not known matches no need.
    fn checkout_of(&self, origin: &RepoOrigin) -> Option<&str> {
        self.origins
            .iter()
            .find(|checkout| match &checkout.mirror {
                CheckoutMirror::Key(key) => key == origin.key(),
                CheckoutMirror::Worktree => {
                    origin.folder().as_deref() == Some(checkout.folder.as_str())
                }
                CheckoutMirror::Elsewhere => false,
            })
            .map(|checkout| checkout.folder.as_str())
    }

    /// Returns the need `name` of the process's manifest file.
    fn need(&self, name: &str) -> Option<&Need> {
        self.needs.iter().find(|need| need.name == name)
    }

    /// Returns the clause that names the repository of a need of the
    /// process's manifest file whose last name is `checkout`, for a bind
    /// to the missing checkout `checkout`: the likely repository to add,
    /// or the folder of the checkout that the workspace already has of it,
    /// or `None` when no need's repository has that name.
    fn likely_repository(&self, checkout: &str) -> Option<String> {
        self.needs.iter().find_map(|need| match &need.provider {
            NeedProvider::Repo(origin) if origin.folder().as_deref() == Some(checkout) => {
                let named = format!(
                    "the need `{}` of {} names the repository {}",
                    need.name,
                    self.needs_file.display(),
                    shown(origin)
                );
                Some(match self.checkout_of(origin) {
                    Some(folder) => {
                        format!("{named}, which the workspace has as the checkout `{folder}`")
                    }
                    None => format!("{named}, which is likely the one to add"),
                })
            }
            NeedProvider::Repo(_) | NeedProvider::Contract(_) => None,
        })
    }

    /// Returns the merged name of `name`, which the manifest of `checkout`
    /// declares.
    fn merged(&self, checkout: Option<&str>, name: &str) -> String {
        match checkout {
            Some(checkout) if self.checkouts.len() > 1 => {
                crate::lookup::prefixed(&crate::lookup::checkout_prefix(checkout), name)
            }
            Some(_) | None => name.to_owned(),
        }
    }

    /// Reports whether `name` starts with the prefix of one of several
    /// checkouts, so it is a merged name of a checkout's unit, which a bind
    /// never names.
    fn is_prefixed(&self, name: &str) -> bool {
        self.checkouts.len() > 1
            && self.checkouts.iter().any(|checkout| {
                name.starts_with(&format!("{}-", crate::lookup::checkout_prefix(checkout)))
            })
    }

    /// Returns the name that the manifest of `checkout` gives the merged
    /// name `merged`.
    fn own_name<'n>(&self, checkout: Option<&str>, merged: &'n str) -> &'n str {
        match checkout {
            Some(checkout) if self.checkouts.len() > 1 => merged
                .strip_prefix(&format!("{}-", crate::lookup::checkout_prefix(checkout)))
                .unwrap_or(merged),
            Some(_) | None => merged,
        }
    }
}

/// Returns the roots of `inputs` that are checkouts: every root but the
/// last, which is the workspace's own directory, as [`super::roots`] lists
/// them.
fn checkout_roots<'r>(inputs: &'r Inputs<'_>) -> &'r [PathBuf] {
    inputs.roots.split_last().map_or(&[][..], |(_, rest)| rest)
}

/// Returns the folder of the directory `path`, its last name.
fn folder(path: &Path) -> Option<String> {
    path.file_name()
        .map(|folder| folder.to_string_lossy().into_owned())
}

/// Returns what the workspace of `inputs` has: the folders of its
/// checkouts, and each unit of its manifest with the ports it uses, which
/// each met variable of the needs plan must name.
pub(super) fn known(inputs: &Inputs<'_>) -> Known {
    let manifest = inputs.manifest;
    Known {
        checkouts: checkout_roots(inputs)
            .iter()
            .filter_map(|root| folder(root))
            .collect(),
        ports: manifest
            .processes
            .keys()
            .chain(manifest.containers.keys())
            .filter_map(|name| {
                let ports = unit_ports(manifest.unit(name)?)
                    .into_iter()
                    .map(str::to_owned)
                    .collect();
                Some((name.clone(), ports))
            })
            .collect(),
        deployed: manifest.deployed.keys().cloned().collect(),
    }
}

/// Returns the consumer keys of the process `name` of `inputs`, by which
/// the deployed tables' `consumers` name it, as [`Place`] holds them.
///
/// # Errors
///
/// Returns the errors of [`placed`].
pub(super) fn consumers(
    inputs: &Inputs<'_>,
    name: &str,
    process: &Process,
) -> Result<Vec<String>, Unrunnable> {
    Place::of(inputs, name, process).map(|place| place.consumers)
}

/// The provider of `multiverse/port`, whose value is a host port.
#[derive(Debug)]
pub(crate) struct PortProvider<'a> {
    /// What it reads.
    neighbours: Neighbours<'a>,
    /// Its kind.
    kind: ProviderKind,
}

/// The provider of `multiverse/url`, whose value is the URL of a port.
#[derive(Debug)]
pub(crate) struct UrlProvider<'a> {
    /// What it reads.
    neighbours: Neighbours<'a>,
    /// Its kind.
    kind: ProviderKind,
}

/// Returns the two providers, which read `neighbours`.
///
/// # Errors
///
/// Returns [`Unrunnable`] when a provider's kind does not parse, which
/// this module's constants always do.
pub(crate) fn providers(
    neighbours: Neighbours<'_>,
) -> Result<(PortProvider<'_>, UrlProvider<'_>), Unrunnable> {
    Ok((
        PortProvider {
            neighbours,
            kind: kind(PORT_KIND)?,
        },
        UrlProvider {
            neighbours,
            kind: kind(URL_KIND)?,
        },
    ))
}

/// Returns the provider kind `text`.
fn kind(text: &str) -> Result<ProviderKind, Unrunnable> {
    text.parse().map_err(|error| Unrunnable {
        kind: UnrunnableKind::Plan,
        unit: None,
        message: format!("the provider kind {text} does not parse: {error}"),
    })
}

impl Provider for PortProvider<'_> {
    fn kind(&self) -> &ProviderKind {
        &self.kind
    }

    fn provide(
        &self,
        name: &Name,
        reference: &ProvidedRef,
        _deadline: Instant,
    ) -> Result<OsString, ProviderError> {
        match self
            .neighbours
            .found(name, reference)
            .map_err(|unknown| unknown.error())?
        {
            Found::Local(target) => self
                .neighbours
                .number(&target)
                .map(|number| OsString::from(number.to_string())),
            // `deployed_target` refuses a port bind to a deployed
            // provider, so this is not reached.
            Found::Deployed(deployed) => Err(ProviderError::new(format!(
                "{} is deployed, and a deployed provider has no local port",
                quoted(&deployed.folder)
            ))),
        }
    }

    fn check(&self, name: &Name, reference: &ProvidedRef) -> Result<(), ProviderError> {
        self.neighbours
            .found(name, reference)
            .map(drop)
            .map_err(|unknown| unknown.error())
    }
}

impl Provider for UrlProvider<'_> {
    fn kind(&self) -> &ProviderKind {
        &self.kind
    }

    fn provide(
        &self,
        name: &Name,
        reference: &ProvidedRef,
        _deadline: Instant,
    ) -> Result<OsString, ProviderError> {
        let target = match self
            .neighbours
            .found(name, reference)
            .map_err(|unknown| unknown.error())?
        {
            Found::Local(target) => target,
            Found::Deployed(deployed) => return Ok(OsString::from(deployed.url)),
        };
        let number = self.neighbours.number(&target)?;
        Ok(OsString::from(
            self.neighbours
                .urls
                .url(&target.port)
                .map_or_else(|| format!("http://127.0.0.1:{number}"), str::to_owned),
        ))
    }

    fn check(&self, name: &Name, reference: &ProvidedRef) -> Result<(), ProviderError> {
        self.neighbours
            .found(name, reference)
            .map(drop)
            .map_err(|unknown| unknown.error())
    }
}

/// What a bind names: a unit and port of the workspace, or a provider
/// that the workspace manifest marks as deployed.
#[derive(Debug, PartialEq, Eq)]
enum Found {
    /// A unit and port of the workspace.
    Local(Target),
    /// A deployed provider.
    Deployed(DeployedTarget),
}

/// The deployed provider that a bind names, and the URL it gives the
/// bind's variable.
#[derive(Debug, PartialEq, Eq)]
struct DeployedTarget {
    /// The folder of the `[deployed.<folder>]` table.
    folder: String,
    /// The origin of the table's `repo`, as mxv's output names it.
    repo: Option<String>,
    /// The URL that the variable receives.
    url: String,
}

/// Returns the deployed provider that the bind `reference` of `variable`
/// reaches, or `None` when it reaches none: a bind with `process` or
/// `app` alone that names `<folder>/<unit>` of a deployed folder the
/// workspace has no checkout of, or a need bind whose repository the
/// workspace has no checkout of and a deployed table matches.
///
/// # Errors
///
/// Returns [`Unknown`] for a `multiverse/port` bind to a deployed
/// provider, and for a bind to one that gives no URL for `variable`.
fn deployed_target(
    place: &Place,
    variable: &Name,
    reference: &ProvidedRef,
) -> Option<Result<DeployedTarget, Unknown>> {
    let process = reference.qualifier("process");
    let app = reference.qualifier("app");
    let need = reference.qualifier(NEED);
    let port = reference.qualifier("port");
    if reference
        .qualifiers()
        .any(|(key, _)| !QUALIFIERS.contains(&key))
    {
        return None;
    }
    let (deployed, unknown) = match (process, app, need) {
        (Some(named), None, None) | (None, Some(named), None) => {
            let (checkout, _) = named.split_once('/')?;
            let deployed = place.deployed_folder(checkout)?;
            (
                deployed,
                Unknown {
                    app: named.to_owned(),
                    port: port.unwrap_or(LISTEN).to_owned(),
                    checkout: Some(checkout.to_owned()),
                    ..Unknown::default()
                },
            )
        }
        (None, None, Some(need)) if port.is_none() => {
            let NeedProvider::Repo(origin) = &place.need(need)?.provider else {
                return None;
            };
            let deployed = place.deployed_of(origin)?;
            (
                deployed,
                Unknown {
                    port: LISTEN.to_owned(),
                    checkout: Some(deployed.folder.clone()),
                    need: NeedNamed::boxed(need, &place.needs_file, None),
                    ..Unknown::default()
                },
            )
        }
        _ => return None,
    };
    let table = format!(
        "{} of {}",
        table_name(&deployed.folder),
        deployed.file.display()
    );
    if reference.kind().as_str() == PORT_KIND {
        return Some(Err(Unknown {
            reason: format!(
                "{table} marks {} as deployed, and a deployed provider has no local port, so a `{PORT_KIND}` bind cannot name it",
                quoted(&deployed.folder)
            ),
            ..unknown
        }));
    }
    let Some(url) = deployed.url_for(&place.consumers, variable) else {
        let consumer = place.consumers.first().map_or("", String::as_str);
        return Some(Err(Unknown {
            reason: format!(
                "{table} gives no URL for {} of `{consumer}`; give the table a `url`, or the consumer an entry such as {} = {{ url = \"https://...\" }} under consumers.\"{consumer}\"",
                variable.as_str(),
                variable.as_str(),
            ),
            ..unknown
        }));
    };
    Some(Ok(DeployedTarget {
        folder: deployed.folder.clone(),
        repo: deployed.repo.as_ref().map(shown),
        url: url.as_str().to_owned(),
    }))
}

/// The unit and port that a bind names.
#[derive(Debug, PartialEq, Eq)]
struct Target {
    /// The unit, by its name in the merged manifest.
    unit: String,
    /// The port, by its name in the merged manifest.
    port: String,
    /// The unit as the bind writes it.
    app: String,
    /// The port by its name in the unit's own manifest.
    shown: String,
}

/// A bind that names no port of the workspace: the unit and the port it
/// asks for, or the need, and what is wrong.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Unknown {
    /// The unit that the bind names, or empty when it names none.
    pub(crate) app: String,
    /// The port that the bind names, or [`LISTEN`] when it names none.
    pub(crate) port: String,
    /// The checkout that the bind names as `<checkout>/<unit>`, or `None`
    /// when it names a bare unit name or none.
    pub(crate) checkout: Option<String>,
    /// The need that the bind names, or `None` when it names a unit.
    pub(crate) need: Option<Box<NeedNamed>>,
    /// What is wrong, in a clause.
    pub(crate) reason: String,
}

/// The need that a refused bind names.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct NeedNamed {
    /// The need's name.
    pub(crate) name: String,
    /// The origin of the need's repository when the workspace has no
    /// checkout of it.
    pub(crate) repo: Option<String>,
    /// Whether `repo` leaves out a password that the need's URL carries.
    pub(crate) credential_removed: bool,
    /// The manifest file that should declare the need.
    pub(crate) file: PathBuf,
}

impl NeedNamed {
    /// Returns the need `name` of the manifest file `file`, whose
    /// repository the workspace has, or `repo` when it has no checkout of
    /// it.
    fn boxed(name: &str, file: &Path, repo: Option<&RepoOrigin>) -> Option<Box<Self>> {
        Some(Box::new(Self {
            name: name.to_owned(),
            repo: repo.map(shown),
            credential_removed: repo.is_some_and(|origin| shown(origin) != origin.as_str()),
            file: file.to_path_buf(),
        }))
    }
}

impl Unknown {
    /// Returns the provider error that states the problem.
    fn error(&self) -> ProviderError {
        ProviderError::new(self.reason.clone())
    }

    /// Returns how a refusal names what the bind asks for: the need, or
    /// the port of the unit.
    fn phrase(&self) -> String {
        match &self.need {
            Some(need) => format!("the need `{}`", need.name),
            None => port_phrase(&self.app, &self.port),
        }
    }
}

/// Returns the unit and port of `manifest` that `reference` names.
///
/// # Errors
///
/// Returns [`Unknown`] when the bind has a qualifier other than `process`,
/// `app`, `port` and `need`, names both `process` and `app` or neither,
/// names a unit the manifest does not have, names a port the unit does not
/// have, or names no port and the unit listens on none, and the errors of
/// [`need_target`] for a bind that names a need.
fn target(manifest: &Manifest, place: &Place, reference: &ProvidedRef) -> Result<Target, Unknown> {
    let process = reference.qualifier("process");
    let app = reference.qualifier("app");
    let named = process.or(app).unwrap_or_default().to_owned();
    let port = reference.qualifier("port");
    let asked = port.unwrap_or(LISTEN).to_owned();
    let unknown = |reason: String| Unknown {
        app: named.clone(),
        port: asked.clone(),
        checkout: named
            .split_once('/')
            .map(|(checkout, _)| checkout.to_owned()),
        reason,
        ..Unknown::default()
    };
    if let Some((key, _)) = reference
        .qualifiers()
        .find(|(key, _)| !QUALIFIERS.contains(key))
    {
        return Err(unknown(format!(
            "the bind has the qualifier `{key}`, and a multiverse bind takes only `process` or `app`, and `port`, or `need` alone"
        )));
    }
    if let Some(need) = reference.qualifier(NEED) {
        if let Some(key) = ["process", "app", "port"]
            .into_iter()
            .find(|key| reference.qualifier(key).is_some())
        {
            return Err(Unknown {
                need: NeedNamed::boxed(need, &place.needs_file, None),
                reason: format!(
                    "the bind names both the need `{need}` and `{key}`, and a need names the unit and port itself, so `need` takes no `process`, `app` or `port` beside it"
                ),
                ..unknown(String::new())
            });
        }
        return need_target(manifest, place, need);
    }
    if let (Some(process), Some(app)) = (process, app) {
        return Err(unknown(format!(
            "the bind names both `process = \"{process}\"` and `app = \"{app}\"`, and names its unit with only one of them"
        )));
    }
    if named.is_empty() {
        return Err(unknown(
            "the bind names no unit, and names one with `process` or `app`".to_owned(),
        ));
    }
    // `<checkout>/<unit>` names a unit of another checkout. A bare name is
    // a unit of the process's own checkout, or else of the workspace's own
    // manifest, whose names are not prefixed.
    let candidates: Vec<(Option<&str>, String)> = match named.split_once('/') {
        Some((checkout, bare)) => {
            if !place.checkouts.iter().any(|known| known == checkout) {
                let likely = place
                    .likely_repository(checkout)
                    .map_or_else(String::new, |likely| format!("; {likely}"));
                return Err(unknown(format!(
                    "the workspace has no checkout `{checkout}`; its checkouts are {}{likely}",
                    listed(&place.checkouts.iter().map(String::as_str).collect())
                )));
            }
            vec![(Some(checkout), place.merged(Some(checkout), bare))]
        }
        None => {
            let mut candidates = vec![(
                place.own.as_deref(),
                place.merged(place.own.as_deref(), &named),
            )];
            if !place.is_prefixed(&named) {
                candidates.push((None, named.clone()));
            }
            candidates
        }
    };
    let Some((checkout, merged, unit)) = candidates
        .into_iter()
        .find_map(|(checkout, merged)| manifest.unit(&merged).map(|unit| (checkout, merged, unit)))
    else {
        return Err(unknown(format!(
            "the workspace's manifest has no unit `{named}`"
        )));
    };
    let ports = unit_ports(unit);
    let own_ports: BTreeSet<&str> = ports
        .iter()
        .map(|port| place.own_name(checkout, port))
        .collect();
    let port = match port {
        Some(port) if ports.contains(place.merged(checkout, port).as_str()) => {
            place.merged(checkout, port)
        }
        Some(port) => {
            return Err(unknown(format!(
                "`{named}` has no port `{port}`; its ports are {}",
                listed(&own_ports)
            )));
        }
        None => match unit {
            Unit::Process(Process {
                listen: Some(listen),
                ..
            }) => listen.clone(),
            Unit::Process(_) | Unit::Container(_) => {
                return Err(unknown(format!(
                    "`{named}` listens on no port, so the bind names one of its ports with `port`; its ports are {}",
                    listed(&own_ports)
                )));
            }
        },
    };
    Ok(Target {
        shown: place.own_name(checkout, &port).to_owned(),
        unit: merged,
        port,
        app: named.clone(),
    })
}

/// Returns the unit and port that the need `name` of the process's
/// manifest file names: in the checkout of the need's repository, the port
/// that `from` names and the unit that listens on it or else uses it, or
/// else the unit that `from` names and its listen port.
///
/// # Errors
///
/// Returns [`Unknown`] when the file declares no need `name`, as when
/// [`crate::needs::parse`] refused its table, when the need names a
/// contract, when the workspace has no checkout of the need's repository,
/// with the repository's origin, and when the checkout has no port or unit
/// that `from` names, or the unit listens on no port.
fn need_target(manifest: &Manifest, place: &Place, name: &str) -> Result<Target, Unknown> {
    let file = place.needs_file.display();
    let unknown = |reason: String| Unknown {
        port: LISTEN.to_owned(),
        need: NeedNamed::boxed(name, &place.needs_file, None),
        reason,
        ..Unknown::default()
    };
    let Some(need) = place.need(name) else {
        return Err(unknown(format!(
            "{file} declares no need `{name}`, and a [needs.{name}] table that mxv refused, such as one that holds as or optional, declares none"
        )));
    };
    let origin = match &need.provider {
        NeedProvider::Repo(origin) => origin,
        NeedProvider::Contract(contract) => {
            return Err(unknown(format!(
                "the need `{name}` of {file} names the contract `{contract}`, and mxv has no catalogue that finds a contract's repository, so the need names its repository with repo"
            )));
        }
    };
    let Some(checkout) = place.checkout_of(origin) else {
        return Err(Unknown {
            need: NeedNamed::boxed(name, &place.needs_file, Some(origin)),
            ..unknown(format!(
                "the workspace has no checkout of {}, which the need `{name}` of {file} names",
                shown(origin)
            ))
        });
    };
    let from = need.from.as_str();
    let wanted = place.merged(Some(checkout), from);
    let units: Vec<(&String, Unit<'_>)> = manifest
        .processes
        .keys()
        .chain(manifest.containers.keys())
        .filter(|unit| place.merged(Some(checkout), place.own_name(Some(checkout), unit)) == **unit)
        .filter_map(|unit| Some((unit, manifest.unit(unit)?)))
        .collect();
    let listens_on = |unit: &Unit<'_>, port: &str| matches!(unit, Unit::Process(Process { listen: Some(listen), .. }) if listen == port);
    let found = units
        .iter()
        .find(|(_, unit)| listens_on(unit, &wanted))
        .or_else(|| {
            units
                .iter()
                .find(|(_, unit)| unit_ports(*unit).contains(wanted.as_str()))
        })
        .map(|(unit, _)| ((*unit).clone(), wanted.clone()));
    let found = match found {
        Some(found) => found,
        None => match units.iter().find(|(unit, _)| **unit == wanted) {
            Some((
                unit,
                Unit::Process(Process {
                    listen: Some(listen),
                    ..
                }),
            )) => ((*unit).clone(), listen.clone()),
            Some(_) => {
                return Err(unknown(format!(
                    "the need `{name}` of {file} names `{from}` of the checkout `{checkout}`, which listens on no port"
                )));
            }
            None => {
                let ports: BTreeSet<&str> = units
                    .iter()
                    .flat_map(|(_, unit)| unit_ports(*unit))
                    .map(|port| place.own_name(Some(checkout), port))
                    .collect();
                return Err(unknown(format!(
                    "the need `{name}` of {file} names `{from}`, and the checkout `{checkout}` has no port or unit `{from}`; its ports are {}",
                    listed(&ports)
                )));
            }
        },
    };
    let (unit, port) = found;
    Ok(Target {
        app: format!("{checkout}/{}", place.own_name(Some(checkout), &unit)),
        shown: place.own_name(Some(checkout), &port).to_owned(),
        unit,
        port,
    })
}

/// Returns `origin` as mxv's output names it: without the password, and
/// the user name of a URL other than SSH, that a URL can carry. An SSH URL
/// keeps its user name, such as `git@`, which selects the account on the
/// host and is no secret, so `mxv add --repo` with the shown origin
/// connects as the same user.
fn shown(origin: &RepoOrigin) -> String {
    crate::mirror::recorded_origin(origin.as_str())
}

/// Returns the ports that `unit` uses: a process's `ports`, its `listen`,
/// the ports its `env` names and its readiness port, and a container's
/// published ports.
fn unit_ports(unit: Unit<'_>) -> BTreeSet<&str> {
    match unit {
        Unit::Process(process) => {
            let mut ports: BTreeSet<&str> = process.ports.values().map(String::as_str).collect();
            ports.extend(process.env.values().flat_map(|value| value.ports()));
            ports.extend(process.listen.as_deref());
            if let Some(ReadyCheck::Port(port)) = process.ready.as_ref().map(|ready| &ready.check) {
                ports.insert(port);
            }
            ports
        }
        Unit::Container(container) => container
            .ports
            .iter()
            .map(|published| published.port.as_str())
            .collect(),
    }
}

/// Returns `ports` as a list of names in backticks, or `none`.
fn listed(ports: &BTreeSet<&str>) -> String {
    if ports.is_empty() {
        return "none".to_owned();
    }
    ports
        .iter()
        .map(|port| format!("`{port}`"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Returns the starmap file of `process`, as an absolute path when the
/// plan's checkout is one, and whether its `starmap` key names it.
fn file_of(inputs: &Inputs<'_>, process: &Process) -> (PathBuf, bool) {
    starmap_file(inputs.checkout, process)
}

/// Returns the starmap file of `process`, below `checkout`, the directory
/// that its manifest's paths are relative to: the file that its `starmap`
/// key names, or else `<cwd>/starmap.toml`, and whether the key names it.
pub(crate) fn starmap_file(checkout: &Path, process: &Process) -> (PathBuf, bool) {
    match &process.starmap {
        Some(starmap) => (checkout.join(starmap), true),
        None => (checkout.join(&process.cwd).join(DEFAULT_FILE), false),
    }
}

/// Returns the spec of `process`, named `name`, and its file, or `None`
/// when the plan reads no starmap file or the process has none.
///
/// # Errors
///
/// Returns [`Unrunnable`] of [`UnrunnableKind::StarmapInvalid`] when the
/// file cannot be read or does not parse.
pub(super) fn spec_of(
    inputs: &Inputs<'_>,
    name: &str,
    process: &Process,
) -> Result<Option<(Spec, PathBuf)>, Unrunnable> {
    if !inputs.read_starmaps {
        return Ok(None);
    }
    let (file, named) = file_of(inputs, process);
    // A failure names the file relative to the process's checkout, whose
    // path has the form of the process's `cwd`, or else relative to the
    // directory that the manifest's paths start from, when the process
    // runs in none of the checkouts.
    let placed = placed(inputs, name, process);
    let root = placed
        .as_ref()
        .map_or(inputs.checkout, |(source, _)| source.as_path());
    if !named {
        // The default file gets the checks that the manifest gives a file
        // its `starmap` key names: a regular file inside the process's
        // checkout, and no symbolic link.
        let (source, _) = placed.as_ref().map_err(Clone::clone)?;
        match crate::manifest::starmap_file_found(&file, source) {
            Ok(()) => {}
            Err(StarmapFound::Missing) => return Ok(None),
            Err(found) => {
                return Err(starmap_invalid(&file, root, name, found_reason(found)));
            }
        }
    }
    let spec = read_spec(&file, root, name)?;
    Ok(Some((spec, file)))
}

/// Returns the spec of the starmap file `file` of the process `name`,
/// whose checkout is `root`.
///
/// # Errors
///
/// Returns [`Unrunnable`] of [`UnrunnableKind::StarmapInvalid`] when the
/// file cannot be read or does not parse. A file that does not parse is
/// named by [`not_parsed`], so the message quotes no value of the file.
pub(crate) fn read_spec(file: &Path, root: &Path, name: &str) -> Result<Spec, Unrunnable> {
    let text = crate::store::read_to_string(file)
        .map_err(|error| starmap_invalid(file, root, name, &format!("cannot be read: {error}")))?;
    Spec::parse(&text)
        .map_err(|error| starmap_invalid(file, root, name, &not_parsed(&text, &error)))
}

/// Returns the failure of the starmap file `file` of the process `name`,
/// whose checkout is `root`, which `reason` says. The failure
/// names the file by its path relative to `root`, as [`quoted_path`]
/// quotes it, and as `(not quoted)` when the file lies outside `root`, so
/// the absolute path and any text that the manifest wrote where a path
/// belongs, such as a secret reference, stay out of the message.
pub(crate) fn starmap_invalid(file: &Path, root: &Path, name: &str, reason: &str) -> Unrunnable {
    let (relative, shown) = file_shown(file, root);
    Unrunnable {
        kind: UnrunnableKind::StarmapInvalid { file: relative },
        unit: Some(name.to_owned()),
        message: format!("the starmap file {shown} of {} {reason}", quoted(name)),
    }
}

/// Returns the path of the starmap file `file` relative to `root`, the
/// checkout that [`spec_of`] names it from, or `None` when it lies outside
/// `root`, with the path as a message names it: through [`quoted_path`],
/// or as `(not quoted)` when it lies outside `root`.
pub(super) fn file_shown(file: &Path, root: &Path) -> (Option<PathBuf>, String) {
    let relative = super::lexical(file)
        .strip_prefix(super::lexical(root))
        .ok()
        .map(Path::to_path_buf);
    let shown = relative.as_deref().map_or_else(
        || "(not quoted)".to_owned(),
        |path| quoted_path(path).to_string(),
    );
    (relative, shown)
}

/// Returns why the starmap file `text` does not parse, as `error` says,
/// with each problem named by its line and its kind's code. A problem that
/// starmap gives no position, which it reports at the span `0..0`, and a
/// file that is too large are named by their code alone. Each line and
/// code is named once, in the order of its first problem.
///
/// The text holds no problem's own message, because starmap quotes the
/// value that a problem is about, which may be a secret's reference.
pub(crate) fn not_parsed(text: &str, error: &SpecError) -> String {
    let mut seen = BTreeSet::new();
    let problems: Vec<String> = error
        .problems()
        .iter()
        .map(|problem| {
            let span = problem.span();
            let kind = problem.kind();
            let code = kind.code();
            if kind == SpecProblemKind::TooLarge || span == (0..0) {
                code.to_owned()
            } else {
                format!("line {} ({code})", line_of(text, span.start))
            }
        })
        .filter(|named| seen.insert(named.clone()))
        .collect();
    format!("does not parse: {}", problems.join(", "))
}

/// Returns the line, counted from 1, that holds the byte `at` of `text`.
fn line_of(text: &str, at: usize) -> usize {
    let before = text.as_bytes().get(..at).unwrap_or(text.as_bytes());
    before.iter().filter(|byte| **byte == b'\n').count() + 1
}

/// Returns why a default starmap file that `found` describes is refused.
pub(crate) fn found_reason(found: StarmapFound) -> &'static str {
    match found {
        StarmapFound::Link => {
            "is a symbolic link or reaches outside the checkout through a linked directory, and a starmap file is a regular file inside the checkout"
        }
        StarmapFound::NotAFile => "is not a regular file",
        StarmapFound::Missing => "does not exist",
        StarmapFound::Unreadable => "cannot be checked, because its file type cannot be read",
    }
}

/// Returns the provided variables of `spec` whose kind is one of the two
/// providers', with their binds.
fn provided_variables(spec: &Spec) -> impl Iterator<Item = (&Name, &ProvidedRef)> {
    spec.variables().filter_map(|(name, variable)| {
        if let Source::Provided(reference) = variable.source()
            && [PORT_KIND, URL_KIND].contains(&reference.kind().as_str())
        {
            Some((name, reference))
        } else {
            None
        }
    })
}

/// Returns how a refusal names the port `port` of `app`: `the listen port
/// of` a unit when the bind names no port, and `the port` otherwise.
fn port_phrase(app: &str, port: &str) -> String {
    if port == LISTEN {
        format!("the listen port of `{app}`")
    } else {
        format!("the port `{port}` of `{app}`")
    }
}

/// Returns the failure of the required variable `variable` of the starmap
/// file `file` of `name`, whose bind names `found`, a unit and port of the
/// manifest that the workspace holds no host port for yet, as `reason`
/// says.
fn unassigned(name: &str, file: &Path, variable: &Name, found: Target, reason: &str) -> Unrunnable {
    Unrunnable {
        message: format!(
            "the starmap file {} of `{name}` binds {} to {}, and {reason}",
            file.display(),
            variable.as_str(),
            port_phrase(&found.app, &found.shown),
        ),
        kind: UnrunnableKind::ProvidedUnassigned(Box::new(ProvidedBind {
            variable: variable.as_str().to_owned(),
            app: found.app,
            port: found.shown,
        })),
        unit: Some(name.to_owned()),
    }
}

/// Returns the refused bind of the variable `variable` of the starmap file
/// `file` of `name`, which `unknown` describes.
fn refused_bind(name: &str, file: &Path, variable: &Name, unknown: Unknown) -> RefusedBind {
    let (need, repo, needs_file) = unknown.need.as_deref().map_or((None, None, None), |need| {
        (
            Some(need.name.clone()),
            need.repo.clone(),
            Some(need.file.clone()),
        )
    });
    let credential_removed = unknown
        .need
        .as_deref()
        .is_some_and(|need| need.credential_removed);
    RefusedBind {
        message: format!(
            "the starmap file {} of `{name}` binds {} to {}, and {}",
            file.display(),
            variable.as_str(),
            unknown.phrase(),
            unknown.reason
        ),
        unit: name.to_owned(),
        variable: variable.as_str().to_owned(),
        app: unknown.app,
        port: unknown.port,
        checkout: unknown.checkout,
        need,
        repo,
        credential_removed,
        file: needs_file,
        reason: unknown.reason,
    }
}

/// Returns the one failure that lists every bind of `binds`, or `None`
/// when `binds` is empty. Its unit is the first bind's process. Its
/// message is the first bind's sentence when it lists one bind, and says
/// how many it lists otherwise.
pub(super) fn refusal(binds: Vec<RefusedBind>) -> Option<Unrunnable> {
    let binds = RefusedBinds::sorted(binds)?;
    let first = binds.first();
    let message = if binds.len() == 1 {
        first.message.clone()
    } else {
        format!(
            "{} provided variables of the workspace's starmap files bind units or ports that the workspace does not have",
            binds.len()
        )
    };
    Some(Unrunnable {
        unit: Some(first.unit.clone()),
        message,
        kind: UnrunnableKind::ProvidedUnknown(Box::new(binds)),
    })
}

/// A provided variable that the plan leaves unset, because the spec marks
/// it optional in local mode and its bind names a unit of a checkout that
/// the workspace does not have, or a need whose repository the workspace
/// has no checkout of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Skipped {
    /// The variable.
    pub(crate) variable: String,
    /// The checkout that its bind names, or the folder that a checkout of
    /// the need's repository would have.
    pub(crate) checkout: String,
    /// The need that the bind names and the origin of its repository, or
    /// `None` when the bind names a unit.
    pub(crate) need: Option<(String, String)>,
    /// The deployed table that the bind reaches and that gives no URL for
    /// the variable, as `[deployed.<folder>] of <file>` or
    /// `a [deployed.*] table of <file>`, or `None` when
    /// the bind reaches no deployed table.
    pub(crate) deployed: Option<String>,
}

impl Skipped {
    /// Returns the note that tells the person about the skip.
    pub(crate) fn note(&self) -> ProcessNote {
        ProcessNote::ProvidedSkipped {
            message: match (&self.deployed, &self.need) {
                (Some(table), _) => format!(
                    "left {} unset, because {table} gives no URL for it",
                    self.variable
                ),
                (None, None) => format!(
                    "left {} unset, because the workspace has no checkout `{}`",
                    self.variable, self.checkout
                ),
                (None, Some((need, origin))) => format!(
                    "left {} unset, because the workspace has no checkout of {origin}, which the need `{need}` names",
                    self.variable
                ),
            },
            variable: self.variable.clone(),
            checkout: self.checkout.clone(),
        }
    }
}

/// Returns the provided variables of `spec` that the plan leaves unset at
/// `place`: each that is optional in local mode and whose bind names
/// `<checkout>/<unit>` with only one of `process` and `app`, where the
/// workspace has no checkout `<checkout>`, or names with `need` alone a
/// need whose repository the workspace has no checkout of. A
/// `multiverse/url` bind that reaches a deployed table that gives no URL
/// for its variable is skipped too. A required variable is never skipped,
/// and a bind whose checkout is present gets the usual checks.
fn skipped(spec: &Spec, place: &Place) -> Vec<Skipped> {
    provided_variables(spec)
        .filter(|(name, _)| {
            spec.variables().any(|(variable, declared)| {
                variable == *name
                    && !matches!(declared.unset().in_mode(Mode::Local), Unset::Required)
            })
        })
        .filter_map(|(name, reference)| {
            let named = match (
                reference.qualifier("process"),
                reference.qualifier("app"),
                reference.qualifier(NEED),
            ) {
                (Some(named), None, None) | (None, Some(named), None) => named,
                (None, None, Some(need)) if reference.qualifier("port").is_none() => {
                    return skipped_need(place, name, reference, need);
                }
                _ => return None,
            };
            let (checkout, _) = named.split_once('/')?;
            if let Some(deployed) = place.deployed_folder(checkout) {
                return without_url(place, name, reference, deployed).map(|table| Skipped {
                    variable: name.as_str().to_owned(),
                    checkout: checkout.to_owned(),
                    need: None,
                    deployed: Some(table),
                });
            }
            (!place.checkouts.iter().any(|known| known == checkout)).then(|| Skipped {
                variable: name.as_str().to_owned(),
                checkout: checkout.to_owned(),
                need: None,
                deployed: None,
            })
        })
        .collect()
}

/// Returns the skip of the optional variable `name`, whose bind names the
/// need `need`, when the need names a repository that the workspace has
/// no checkout of, or `None` otherwise.
fn skipped_need(
    place: &Place,
    name: &Name,
    reference: &ProvidedRef,
    need: &str,
) -> Option<Skipped> {
    let NeedProvider::Repo(origin) = &place.need(need)?.provider else {
        return None;
    };
    if let Some(deployed) = place.deployed_of(origin) {
        return without_url(place, name, reference, deployed).map(|table| Skipped {
            variable: name.as_str().to_owned(),
            checkout: deployed.folder.clone(),
            need: Some((need.to_owned(), shown(origin))),
            deployed: Some(table),
        });
    }
    place.checkout_of(origin).is_none().then(|| Skipped {
        variable: name.as_str().to_owned(),
        checkout: origin.folder().unwrap_or_default(),
        need: Some((need.to_owned(), shown(origin))),
        deployed: None,
    })
}

/// Returns `[deployed.<folder>] of <file>` for `deployed`, or
/// `a [deployed.*] table of <file>` when its folder is not quotable, the
/// table that the `multiverse/url` bind `reference` of `name` reaches,
/// when it gives no URL for `name`, or `None` when it gives one or the
/// bind is of another kind, which the plan checks as usual.
fn without_url(
    place: &Place,
    name: &Name,
    reference: &ProvidedRef,
    deployed: &Deployed,
) -> Option<String> {
    (reference.kind().as_str() == URL_KIND && deployed.url_for(&place.consumers, name).is_none())
        .then(|| {
            format!(
                "{} of {}",
                table_name(&deployed.folder),
                deployed.file.display()
            )
        })
}

/// Checks the bind of each provided variable of the starmap file of
/// `process`, named `name`, against the workspace's manifest, without
/// resolving any value. It needs no ports, so it runs before `up` gives the
/// workspace any. It admits each variable that [`skipped`] leaves unset.
///
/// # Errors
///
/// Returns [`Unrunnable`] of [`UnrunnableKind::StarmapInvalid`] for a file
/// that cannot be read or does not parse.
///
/// Returns each bind that names no port of the workspace, for the caller
/// to report with the binds of the other processes through [`refusal`].
pub(super) fn check(
    inputs: &Inputs<'_>,
    name: &str,
    process: &Process,
) -> Result<Vec<RefusedBind>, Unrunnable> {
    let Some((spec, file)) = spec_of(inputs, name, process)? else {
        return Ok(Vec::new());
    };
    check_spec(inputs, name, process, &spec, &file).map(|checked| checked.refused)
}

/// What [`check_spec`] found: the variables that the plan leaves unset,
/// and the binds that it refuses.
struct Checked {
    /// The variables that the plan leaves unset, which the check admits.
    skipped: Vec<Skipped>,
    /// Each bind that names no port of the workspace, in the order of
    /// its variable.
    refused: Vec<RefusedBind>,
}

/// Checks the binds of `spec`, the starmap file `file` of `process`,
/// named `name`, through [`check_binds`], and returns the variables that
/// the plan leaves unset and every bind that it refuses.
fn check_spec(
    inputs: &Inputs<'_>,
    name: &str,
    process: &Process,
    spec: &Spec,
    file: &Path,
) -> Result<Checked, Unrunnable> {
    let place = Place::of(inputs, name, process)?;
    let skipped = skipped(spec, &place);
    let neighbours = Neighbours::new(inputs, &place);
    let (port, url) = providers(neighbours)?;
    let refused = check_binds(spec, &[&port, &url])
        .into_iter()
        .filter(|failure| {
            !skipped
                .iter()
                .any(|skip| skip.variable == failure.name.as_str())
        })
        .map(|failure| {
            let unknown = provided_variables(spec)
                .find(|(variable, _)| **variable == failure.name)
                .and_then(|(variable, reference)| neighbours.found(variable, reference).err())
                .unwrap_or_else(|| Unknown {
                    port: LISTEN.to_owned(),
                    reason: failure.error.to_string(),
                    ..Unknown::default()
                });
            refused_bind(name, file, &failure.name, unknown)
        })
        .collect();
    Ok(Checked { skipped, refused })
}

/// The provided variables of a process: the value of each by variable
/// name, those that the plan leaves unset, and how the plan met each.
#[derive(Debug, Default)]
pub(super) struct Provided {
    /// The value of each variable that resolved, by variable name.
    pub(super) values: BTreeMap<String, String>,
    /// The variables that the plan leaves unset, because each is optional
    /// and its bind names a checkout that the workspace does not have.
    pub(super) skipped: Vec<Skipped>,
    /// Each provided variable of the starmap file, in name order, with the
    /// unit and port that met it or [`Met::Unset`], for the needs plan.
    pub(super) met: Vec<ProvidedVariable>,
}

/// Returns the value of each provided variable of the starmap file of
/// `process`, named `name`, by variable name, and the variables that
/// [`skipped`] leaves unset. A variable that the spec marks optional and
/// whose port has no host port yet is left out too, with no note.
///
/// # Errors
///
/// Returns the errors of [`check`], [`Unrunnable`] of
/// [`UnrunnableKind::ProvidedUnknown`] that lists every bind that
/// [`check`] refuses, and of [`UnrunnableKind::ProvidedUnassigned`] for
/// the first required variable whose port has no host port.
pub(super) fn values(
    inputs: &Inputs<'_>,
    name: &str,
    process: &Process,
) -> Result<Provided, Unrunnable> {
    let Some((spec, file)) = spec_of(inputs, name, process)? else {
        return Ok(Provided::default());
    };
    let Checked { skipped, refused } = check_spec(inputs, name, process, &spec, &file)?;
    if let Some(failure) = refusal(refused) {
        return Err(failure);
    }
    let wanted: BTreeMap<&Name, &ProvidedRef> = provided_variables(&spec).collect();
    if wanted.is_empty() {
        return Ok(Provided::default());
    }
    let (source, _) = placed(inputs, name, process)?;
    let place = Place::of(inputs, name, process)?;
    let neighbours = Neighbours::new(inputs, &place);
    let (port, url) = providers(neighbours)?;
    // No caller value is passed, because a provider of each kind is
    // registered and a provided variable never takes the caller's value
    // then.
    let caller = Bindings::new();
    let context = Context::new(
        Places::new(source),
        &caller,
        crate::clock::now() + RESOLVE_WAIT,
    )
    .provider(&port)
    .provider(&url);
    let resolution = resolve(&spec, Mode::Local, &context);
    let mut wrong = Vec::new();
    let mut unassigned_first = None;
    for failure in &resolution.failures {
        let Some(reference) = wanted.get(&failure.name) else {
            continue;
        };
        if !is_required(&spec, &failure.name) {
            continue;
        }
        let reason = if let ResolveProblem::Provider(error) = &failure.problem {
            error.to_string()
        } else {
            "starmap could not resolve it".to_owned()
        };
        match neighbours.found(&failure.name, reference) {
            Err(unknown) => wrong.push(refused_bind(name, &file, &failure.name, unknown)),
            // The bind names a unit and a port of the manifest, and the
            // workspace holds no host port for that port yet.
            Ok(Found::Local(found)) => {
                unassigned_first
                    .get_or_insert_with(|| unassigned(name, &file, &failure.name, found, &reason));
            }
            // A deployed provider gives its URL without waiting on
            // anything, so starmap failed it for a reason of its own.
            Ok(Found::Deployed(deployed)) => wrong.push(refused_bind(
                name,
                &file,
                &failure.name,
                Unknown {
                    port: LISTEN.to_owned(),
                    checkout: Some(deployed.folder),
                    reason,
                    ..Unknown::default()
                },
            )),
        }
    }
    if let Some(failure) = refusal(wrong).or(unassigned_first) {
        return Err(failure);
    }
    let values: BTreeMap<String, String> = resolution
        .bindings
        .iter()
        .filter(|(variable, _)| wanted.contains_key(variable))
        .filter_map(|(variable, bound)| {
            let value = if let Bound::Plain(raw) = bound {
                raw.clone().into_string().ok()?
            } else if let Bound::Secret(secret) = bound {
                secret.expose().to_owned()
            } else {
                return None;
            };
            Some((variable.as_str().to_owned(), value))
        })
        .collect();
    let met = wanted
        .iter()
        .map(|(variable, reference)| {
            let met = match neighbours.found(variable, reference) {
                Ok(Found::Local(found)) if values.contains_key(variable.as_str()) => Met::Port {
                    checkout: found
                        .app
                        .split_once('/')
                        .map(|(checkout, _)| checkout.to_owned()),
                    unit: found.unit,
                    port: found.port,
                },
                Ok(Found::Deployed(deployed)) if values.contains_key(variable.as_str()) => {
                    Met::Deployed {
                        folder: deployed.folder,
                        repo: deployed.repo,
                        url: deployed.url,
                    }
                }
                Ok(_) | Err(_) => Met::Unset,
            };
            ProvidedVariable {
                variable: variable.as_str().to_owned(),
                required: is_required(&spec, variable),
                met,
            }
        })
        .collect();
    Ok(Provided {
        values,
        skipped,
        met,
    })
}

/// Returns one warning for each host of a deployed provider that `met`,
/// the provided variables of the sandboxed process `name`, binds: the
/// sandbox lets the process reach no host off the machine until phase's
/// allowlist proxy exists, so its calls to the host fail, and `up` starts
/// it anyway.
pub(super) fn unreachable(name: &str, met: &[ProvidedVariable]) -> Vec<ProcessNote> {
    let hosts: BTreeSet<String> = met
        .iter()
        .filter_map(|provided| match &provided.met {
            Met::Deployed { url, .. } => url
                .parse::<crate::manifest::deployed::DeployedUrl>()
                .ok()
                .map(|url| url.host().to_owned()),
            Met::Port { .. } | Met::Unset => None,
        })
        .collect();
    hosts
        .into_iter()
        .map(|host| ProcessNote::DeployedUnreachable {
            message: format!(
                "started `{name}`, which is sandboxed and binds the deployed host {host}, and the sandbox lets it reach no host off the machine until phase's allowlist proxy exists, so its calls to {host} fail"
            ),
            host,
        })
        .collect()
}

/// Reports whether `spec` requires the variable `name` in local mode.
fn is_required(spec: &Spec, name: &Name) -> bool {
    spec.variables().any(|(variable, declared)| {
        variable == name && matches!(declared.unset().in_mode(Mode::Local), Unset::Required)
    })
}
