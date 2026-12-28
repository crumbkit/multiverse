//! The checkouts of a workspace as a bind of one process sees them: what its
//! names and needs mean there, and which of them the workspace has.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::target::unit_ports;
use crate::manifest::deployed::Deployed;
use crate::manifest::{MANIFEST_FILE, Process};
use crate::mirror::RepoOrigin;
use crate::needs::{Holder, Known, Need, Provider as NeedProvider};
use crate::paths::lexical;
use crate::phase_plan::{CheckoutMirror, CheckoutOrigin, Inputs, Unrunnable, placed};
use crate::printable::in_quotes;

/// The checkouts of a workspace, by name, and the one that holds a
/// process. A bind names a unit of the process's own checkout by its bare
/// name, and a unit of another checkout as `<checkout>/<unit>`. In a
/// workspace of several checkouts the merged manifest prefixes each
/// checkout's names, and the place turns a bind's names into merged ones.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Place {
    /// The names of the workspace's checkouts, their folders. It is empty
    /// when the plan does not know them.
    pub(super) checkouts: Vec<String>,
    /// The checkout that holds the process, or `None` when the process
    /// runs from the workspace's own directory or the checkouts are not
    /// known.
    pub(super) own: Option<String>,
    /// The needs of the manifest file that declares the process, which
    /// [`crate::needs::parse`] accepted.
    needs: Vec<Need>,
    /// The manifest file that declares the process's needs.
    pub(super) needs_file: PathBuf,
    /// Whether that file is the workspace manifest, and not a checkout's own.
    pub(super) needs_of_workspace: bool,
    /// Each checkout of the workspace with its mirror, which a need's
    /// repository is matched against.
    origins: Vec<CheckoutOrigin>,
    /// The workspace manifest's deployed providers, by folder.
    deployed: BTreeMap<String, Deployed>,
    /// The keys that a deployed table's `consumers` name the process by:
    /// `<checkout>/<unit>` for a unit of a checkout, and its bare name for
    /// a unit of the workspace manifest.
    pub(super) consumers: Vec<String>,
}

impl Place {
    /// Returns the place of the process `name` of `inputs`. The checkouts
    /// are every root but the last, which is the workspace's own
    /// directory, as [`super::super::roots`] lists them.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`placed`].
    pub(super) fn of(
        inputs: &Inputs<'_>,
        name: &str,
        process: &Process,
    ) -> Result<Self, Unrunnable> {
        let (source, _) = placed(inputs, name, process)?;
        let roots = checkout_roots(inputs);
        let checkouts: Vec<String> = roots.iter().filter_map(|root| folder(root)).collect();
        let own_root = roots.iter().find(|root| lexical(root) == lexical(&source));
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
        let needs_of_workspace = own_needs.is_none() && inputs.workspace_dir.is_some();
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
            needs_of_workspace,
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
    pub(super) fn deployed_of(&self, origin: &RepoOrigin) -> Option<&Deployed> {
        if self.checkout_of(origin).is_some() {
            return None;
        }
        self.deployed
            .values()
            .find(|deployed| deployed.matches(origin))
    }

    /// Returns the deployed table of the folder `checkout`, when the
    /// workspace has no checkout of that folder.
    pub(super) fn deployed_folder(&self, checkout: &str) -> Option<&Deployed> {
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
    pub(super) fn checkout_of(&self, origin: &RepoOrigin) -> Option<&str> {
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
    pub(super) fn need(&self, name: &str) -> Option<&Need> {
        self.needs.iter().find(|need| need.name == name)
    }

    /// Returns the clause that names the repository of a need of the
    /// process's manifest file whose last name is `checkout`, for a bind
    /// to the missing checkout `checkout`: the likely repository to add,
    /// or the folder of the checkout that the workspace already has of it,
    /// or `None` when no need's repository has that name.
    pub(super) fn likely_repository(&self, checkout: &str) -> Option<String> {
        self.needs.iter().find_map(|need| match &need.provider {
            NeedProvider::Repo(origin) if origin.folder().as_deref() == Some(checkout) => {
                let named = format!(
                    "the need `{}` of {} names the repository {}",
                    need.name,
                    in_quotes(&self.needs_file.display()),
                    in_quotes(&origin.without_another_user())
                );
                Some(match self.checkout_of(origin) {
                    Some(folder) => {
                        format!(
                            "{named}, which the workspace has as the checkout {folder}",
                            folder = in_quotes(&folder)
                        )
                    }
                    None => format!("{named}, which is likely the one to add"),
                })
            }
            NeedProvider::Repo(_) | NeedProvider::Contract(_) => None,
        })
    }

    /// Returns the merged name of `name`, which the manifest of `checkout`
    /// declares.
    pub(super) fn merged(&self, checkout: Option<&str>, name: &str) -> String {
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
    pub(super) fn is_prefixed(&self, name: &str) -> bool {
        self.checkouts.len() > 1
            && self.checkouts.iter().any(|checkout| {
                name.starts_with(&format!("{}-", crate::lookup::checkout_prefix(checkout)))
            })
    }

    /// Returns the name that the manifest of `checkout` gives the merged
    /// name `merged`.
    pub(super) fn own_name<'n>(&self, checkout: Option<&str>, merged: &'n str) -> &'n str {
        match checkout {
            Some(checkout) if self.checkouts.len() > 1 => merged
                .strip_prefix(&format!("{}-", crate::lookup::checkout_prefix(checkout)))
                .unwrap_or(merged),
            Some(_) | None => merged,
        }
    }
}

/// Returns the roots of `inputs` that are checkouts: every root but the
/// last, which is the workspace's own directory, as [`super::super::roots`] lists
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
pub(in crate::phase_plan) fn known(inputs: &Inputs<'_>) -> Known {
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
                let ports = unit_ports(manifest.unit(name.as_str())?).into_iter();
                Some((name.to_string(), ports.map(str::to_owned).collect()))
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
pub(in crate::phase_plan) fn consumers(
    inputs: &Inputs<'_>,
    name: &str,
    process: &Process,
) -> Result<Vec<String>, Unrunnable> {
    Place::of(inputs, name, process).map(|place| place.consumers)
}
