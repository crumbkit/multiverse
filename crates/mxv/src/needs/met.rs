//! `mxv needs -w NAME`, which says which checkout of a workspace meets each
//! need of its checkouts, and the URL that each variable bound to the need
//! receives.
//!
//! It reads the workspace's record, its checkouts' `mxv.toml` and starmap
//! files, and the plan that `mxv status` also reads, which holds no value
//! of any secret. A URL's user name and password print as `<userinfo>`.

use std::collections::BTreeMap;
use std::process::ExitCode;

use crumbkit::{Document, Row, Run};
use multiverse::needs::follow::checkout_of;
use multiverse::needs::{self, NeedVariable, Provider};
use multiverse::{MANIFEST_FILE, Manifest, Workspace, checkout_prefix, prefixed};
use schemars::JsonSchema;
use serde::Serialize;

use super::NeedsArgs;
use super::or_none::or_none;
use crate::environment::Environment;
use crate::failures::MxvFailure;
use crate::run_failures::RunFailure;
use crate::verbs;

/// The document that `mxv needs -w` prints.
pub(crate) const NEEDS_MET: Document<Vec<NeedMetRow>> = Document::new(
    "mxv",
    "needs-met",
    1,
    "Each need of each checkout of the workspace, with the checkout or deployed provider that meets it and each variable bound to it with the URL it receives.",
);

/// One need of a checkout, as `mxv needs -w` prints it.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct NeedMetRow {
    /// The folder of the checkout that declares the need.
    consumer: String,
    /// The need's table name.
    need: String,
    /// The folder of the checkout that meets the need, `deployed:<folder>`
    /// when a `[deployed.<folder>]` table of the workspace manifest meets
    /// it, or null when nothing in the workspace meets it.
    #[serde(serialize_with = "or_none")]
    met_by: Option<String>,
    /// Each provided variable whose bind names the need.
    #[serde(serialize_with = "or_none")]
    variables: Vec<MetVariable>,
}

/// A provided variable whose bind names a need.
#[derive(Debug, Serialize, JsonSchema)]
struct MetVariable {
    /// The process that receives the variable, by its name in the
    /// workspace's merged manifest.
    process: String,
    /// The variable.
    name: String,
    /// The URL that the variable receives, with a user name and password
    /// printed as `<userinfo>`, or null for a variable that receives a
    /// port number, that the plan leaves unset, or before the first `mxv up`
    /// gave the workspace its ports.
    url: Option<String>,
}

impl Row for NeedMetRow {
    const COLUMNS: &'static [&'static str] = &["consumer", "need", "met_by", "variables"];
    // A person copies the folder into the next command.
    const UNCUT_COLUMNS: &'static [&'static str] = &["consumer"];
}

/// Runs `mxv needs -w` and prints its result.
pub(crate) fn finish(output: Run, environment: &Environment, args: &NeedsArgs) -> ExitCode {
    crumbkit::finish(output, NEEDS_MET, needs_met(environment, args))
}

/// Returns a row for each need of each checkout of the workspace that
/// `args` names, in the order of the checkouts and then of the needs.
fn needs_met(
    environment: &Environment,
    args: &NeedsArgs,
) -> Result<Vec<NeedMetRow>, crumbkit::Error> {
    let text = args.workspace.clone().unwrap_or_default();
    let name = verbs::parse_name(&text)?;
    let workspace = verbs::workspaces(environment)?
        .find(&name)
        .map_err(MxvFailure::from)?
        .ok_or(MxvFailure::NotFound { name: text })?;
    let mirrors = environment.mirrors()?;
    let merged = workspace.manifest().ok().flatten();
    let deployed = merged
        .as_ref()
        .map(|manifest| manifest.deployed.clone())
        .unwrap_or_default();
    let urls = match &merged {
        Some(manifest) => environment.runs()?.need_urls(&workspace, manifest),
        None => None,
    }
    .unwrap_or_default();
    let mut rows = Vec::new();
    for checkout in &workspace.checkouts {
        let Some(manifest) = Manifest::read(&checkout.path).map_err(RunFailure::manifest)? else {
            continue;
        };
        let text = Manifest::read_text(&checkout.path.join(MANIFEST_FILE))
            .map_err(RunFailure::manifest)?
            .unwrap_or_default();
        let parsed = needs::parse(&text, &|unit| manifest.unit(unit).is_some());
        let bound = needs::need_variables(&manifest, &checkout.path).map_err(|unrunnable| {
            super::starmap_invalid(&checkout.path.display().to_string(), unrunnable)
        })?;
        for need in &parsed.declared.needs {
            let met_by = match &need.provider {
                Provider::Repo(origin) => {
                    checkout_of(&workspace, Some(&mirrors), origin).or_else(|| {
                        deployed
                            .values()
                            .find(|deployed| deployed.matches(origin))
                            .map(|deployed| format!("deployed:{}", deployed.folder))
                    })
                }
                Provider::Contract(_) | _ => None,
            };
            rows.push(NeedMetRow {
                consumer: checkout.name.clone(),
                need: need.name.clone(),
                met_by,
                variables: variables(&workspace, &checkout.name, &need.name, &bound, &urls),
            });
        }
    }
    Ok(rows)
}

/// Returns the variables of `bound`, those of the checkout `folder` of
/// `workspace`, whose bind names the need `need`, each with the URL that
/// `urls` gives it.
fn variables(
    workspace: &Workspace,
    folder: &str,
    need: &str,
    bound: &[NeedVariable],
    urls: &BTreeMap<(String, String), Option<String>>,
) -> Vec<MetVariable> {
    bound
        .iter()
        .filter(|variable| variable.need == need)
        .map(|variable| {
            let process = if workspace.checkouts.len() > 1 {
                prefixed(&checkout_prefix(folder), &variable.unit)
            } else {
                variable.unit.clone()
            };
            let url = if variable.url {
                urls.get(&(process.clone(), variable.variable.clone()))
                    .cloned()
                    .flatten()
            } else {
                None
            };
            MetVariable {
                process,
                name: variable.variable.clone(),
                url,
            }
        })
        .collect()
}
