//! The summary that `mxv status` prints above its rows.

use std::fmt;

use multiverse::{
    Backend, Checkout, ConsumerValue, Deployed, Manifest, Workspace, each_in_quotes, in_quotes,
};
use schemars::JsonSchema;
use serde::Serialize;

use super::placed::ManifestRow;
use crate::run_failures::RunFailure;

/// What `mxv status` says above its rows: which manifest the workspace
/// reads, whether it could be read, and its warnings.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct StatusSummary {
    /// Which manifest the workspace's commands read: `workspace` for the
    /// workspace manifest above the checkout, `repository` for the
    /// checkout's own `mxv.toml`, `merged` for the files of a workspace
    /// with several checkouts, or `none` for a bare workspace.
    manifest: ManifestRow,
    /// The path of the manifest that the workspace's commands read, or
    /// null when they read none. For a merged manifest, it is the
    /// workspace manifest when it exists, or else the first checkout's
    /// `mxv.toml`.
    manifest_path: Option<String>,
    /// Every file that the workspace's commands read.
    manifest_paths: Vec<String>,
    /// The manifest's error when it cannot be read or does not parse, in
    /// which case the rows come from the run records alone, or null.
    manifest_error: Option<String>,
    /// The code of `manifest_error`, such as `mxv::manifest::unreadable`
    /// for a symbolic link that leads nowhere, which `mxv up` fails with,
    /// or null.
    manifest_error_code: Option<String>,
    /// One sentence for each table of the manifest that mxv ignores
    /// although its name is close to one of mxv's own, such as
    /// `[proceses.web]`, and for each mistake that mxv accepts, such as a
    /// route that no unit can serve.
    warnings: Vec<String>,
    /// Each checkout of the workspace, with the branch and commit it has
    /// checked out and how many of its entries are uncommitted or
    /// untracked.
    checkouts: Vec<CheckoutStateRow>,
    /// Whether `mxv pin` keeps `mxv reclaim` from stopping the workspace.
    pinned: bool,
    /// What `mxv reclaim` stopped, which `mxv up` starts again, or null
    /// when reclaim has not stopped the workspace since the last `up` or
    /// `down`.
    reclaimed: Option<ReclaimedRow>,
    /// Each provider that the workspace manifest's `[deployed.<folder>]`
    /// tables mark as deployed, which the workspace reaches at a URL in
    /// place of a checkout.
    deployed: Vec<DeployedRow>,
}

/// A provider that the workspace manifest marks as deployed, as
/// `mxv status` reports it. It names each secret by its reference and
/// holds no value.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct DeployedRow {
    /// The checkout folder that binds name, such as `auth`.
    folder: String,
    /// The origin of the provider's repository that a need's `repo` is
    /// matched against, or null when a need matches by the folder.
    repo: Option<String>,
    /// The URL that every bind to the folder receives, or null when only
    /// consumers' entries give URLs.
    url: Option<String>,
    /// Each consumer variable that an entry gives its own URL or secret
    /// reference.
    consumers: Vec<DeployedConsumerRow>,
}

/// One consumer variable of a deployed provider.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct DeployedConsumerRow {
    /// The consumer, as `<checkout>/<unit>` or a unit of the workspace
    /// manifest.
    consumer: String,
    /// The variable.
    variable: String,
    /// The URL that the variable receives, or null for a secret.
    url: Option<String>,
    /// The 1Password reference that the secret is read from, or null for
    /// a URL. It is the reference's text, never the value.
    secret: Option<String>,
}

impl DeployedRow {
    /// Returns the row of `deployed`.
    fn of(deployed: &Deployed) -> Self {
        Self {
            folder: deployed.folder.clone(),
            repo: deployed
                .repo
                .as_ref()
                // The manifest refuses a `repo` with a user name, a
                // password, a query or a fragment, so the origin printed
                // here carries none of them.
                .map(ToString::to_string),
            url: deployed.url.as_ref().map(ToString::to_string),
            consumers: deployed
                .consumers
                .iter()
                .flat_map(|(consumer, variables)| {
                    variables.iter().map(|(variable, value)| {
                        let (url, secret) = match value {
                            ConsumerValue::Url(url) => (Some(url.to_string()), None),
                            ConsumerValue::Secret(reference) => (None, Some(reference.to_string())),
                            _ => (None, None),
                        };
                        DeployedConsumerRow {
                            consumer: consumer.clone(),
                            variable: variable.to_string(),
                            url,
                            secret,
                        }
                    })
                })
                .collect(),
        }
    }
}

impl fmt::Display for DeployedRow {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let repo = self
            .repo
            .as_ref()
            .map_or_else(String::new, |repo| format!(" ({repo})"));
        match &self.url {
            Some(url) => write!(
                formatter,
                "The provider {}{repo} is deployed at {url}.",
                in_quotes(&self.folder),
                repo = in_quotes(&repo),
                url = in_quotes(&url)
            )?,
            None => write!(
                formatter,
                "The provider {}{repo} is deployed.",
                in_quotes(&self.folder)
            )?,
        }
        for consumer in &self.consumers {
            match (&consumer.url, &consumer.secret) {
                (Some(url), _) => write!(
                    formatter,
                    " {} of {} receives {url}.",
                    consumer.variable,
                    in_quotes(&consumer.consumer),
                    url = in_quotes(&url)
                )?,
                (None, Some(secret)) => write!(
                    formatter,
                    " {} of {} is read from {secret}.",
                    consumer.variable,
                    in_quotes(&consumer.consumer),
                    secret = in_quotes(&secret)
                )?,
                (None, None) => {}
            }
        }
        Ok(())
    }
}

/// What `mxv reclaim` stopped in a workspace, as `mxv status` reports it.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct ReclaimedRow {
    /// The units that ran when reclaim stopped them.
    processes: Vec<String>,
}

/// One checkout of a workspace, as `mxv status` reports it.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct CheckoutStateRow {
    /// The checkout's folder, which `mxv cd <NAME> <CHECKOUT>` takes.
    name: String,
    /// The checkout's directory.
    path: String,
    /// The branch that the checkout has checked out, or null for a
    /// detached `HEAD` or a checkout that git cannot read.
    branch: Option<String>,
    /// The commit that the checkout's `HEAD` names, or null.
    commit: Option<String>,
    /// How many entries of the checkout are uncommitted changes or
    /// untracked paths, as `git status --porcelain` counts them, or null
    /// when git cannot read the checkout.
    changes: Option<usize>,
    /// Why git cannot read the checkout, such as a directory that is
    /// gone, or null.
    problem: Option<String>,
}

impl CheckoutStateRow {
    /// Returns the state of `checkout` that `backend` reads.
    pub(crate) fn read(backend: &impl Backend, checkout: &Checkout) -> Self {
        let mut row = Self {
            name: checkout.name.clone(),
            path: checkout.path.display().to_string(),
            branch: None,
            commit: None,
            changes: None,
            problem: None,
        };
        if !checkout.path.is_dir() {
            row.problem = Some("its directory is gone".to_owned());
            return row;
        }
        let head = match backend.head(&checkout.path) {
            Ok(head) => head,
            Err(error) => {
                row.problem = Some(error.to_string());
                return row;
            }
        };
        let own = head.toplevel.as_deref().is_some_and(|toplevel| {
            toplevel.canonicalize().ok() == checkout.path.canonicalize().ok()
        });
        if !own {
            row.problem = Some(match &head.toplevel {
                Some(toplevel) => format!(
                    "it has no .git of its own, so git reads the repository at {}",
                    in_quotes(&toplevel.display())
                ),
                None => "it is not a git checkout".to_owned(),
            });
            return row;
        }
        match backend.changes(&checkout.path) {
            Ok(changes) => {
                row.branch = head.branch;
                row.commit = head.commit;
                row.changes = Some(changes.changed.len());
            }
            Err(error) => row.problem = Some(error.to_string()),
        }
        row
    }
}

impl fmt::Display for CheckoutStateRow {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(problem) = &self.problem {
            return write!(
                formatter,
                "The checkout {} at {} cannot be read: {problem}.",
                in_quotes(&self.name),
                in_quotes(&self.path)
            );
        }
        let commit = self
            .commit
            .as_deref()
            .map_or("no commit", |commit| commit.get(..12).unwrap_or(commit));
        let changes = self.changes.unwrap_or_default();
        match &self.branch {
            Some(branch) => write!(
                formatter,
                "The checkout {} at {} is on {branch} at {commit}, with {changes} uncommitted or untracked entries.",
                in_quotes(&self.name),
                in_quotes(&self.path),
                branch = in_quotes(&branch)
            ),
            None => write!(
                formatter,
                "The checkout {} at {} has a detached HEAD at {commit}, with {changes} uncommitted or untracked entries.",
                in_quotes(&self.name),
                in_quotes(&self.path)
            ),
        }
    }
}

impl StatusSummary {
    /// Returns the summary of a status of `workspace`, whose manifest is
    /// `manifest`, or failed with `error`, and whose checkouts are in the
    /// states `checkouts`.
    pub(crate) fn new(
        workspace: &Workspace,
        manifest: Option<&Manifest>,
        error: Option<&RunFailure>,
        checkouts: Vec<CheckoutStateRow>,
    ) -> Self {
        let inputs = workspace.manifest_inputs();
        Self {
            manifest: inputs.source().into(),
            manifest_path: inputs.chosen().map(|path| path.display().to_string()),
            manifest_paths: inputs
                .files()
                .iter()
                .map(|path| path.display().to_string())
                .collect(),
            manifest_error: error.map(ToString::to_string),
            manifest_error_code: error
                .map(|error| crumbkit::Spelling::COLONS.spell(crumbkit::Failure::code(error))),
            warnings: manifest
                .map(|manifest| manifest.warnings.clone())
                .unwrap_or_default(),
            checkouts,
            pinned: workspace.pinned,
            reclaimed: workspace.reclaimed.as_ref().map(|reclaimed| ReclaimedRow {
                processes: reclaimed.processes.clone(),
            }),
            deployed: manifest
                .map(|manifest| manifest.deployed.values().map(DeployedRow::of).collect())
                .unwrap_or_default(),
        }
    }
}

/// Prints which manifest the workspace reads, one more line when the
/// manifest cannot be read or does not parse, a line for each warning, and
/// a line for each checkout.
impl fmt::Display for StatusSummary {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (&self.manifest, &self.manifest_path) {
            (ManifestRow::Workspace, Some(path)) => {
                write!(
                    formatter,
                    "The manifest is the workspace manifest {path}.",
                    path = in_quotes(&path)
                )?;
            }
            (ManifestRow::Repository, Some(path)) => {
                write!(
                    formatter,
                    "The manifest is the repository's {path}.",
                    path = in_quotes(&path)
                )?;
            }
            (ManifestRow::Merged, Some(_)) => {
                write!(
                    formatter,
                    "The manifest merges {}.",
                    each_in_quotes(&self.manifest_paths, ", ")
                )?;
            }
            _ => formatter.write_str("The workspace has no manifest.")?,
        }
        if let Some(error) = &self.manifest_error {
            write!(
                formatter,
                "\nThe manifest cannot be used, so the units come from the run records: {error}"
            )?;
        }
        for warning in &self.warnings {
            write!(formatter, "\nWarning: {warning}.")?;
        }
        if let Some(reclaimed) = &self.reclaimed {
            write!(
                formatter,
                "\nmxv reclaim stopped {} to free memory.",
                reclaimed.processes.join(", ")
            )?;
        }
        if self.pinned {
            formatter.write_str("\nThe workspace is pinned, so mxv reclaim never stops it.")?;
        }
        for checkout in &self.checkouts {
            write!(formatter, "\n{checkout}")?;
        }
        for deployed in &self.deployed {
            write!(formatter, "\n{deployed}")?;
        }
        Ok(())
    }
}
