//! The verb `definition`, which prints one checkout's service definition:
//! what its repository needs, provides and runs, as the document
//! `mxv/definition/v1`.
//!
//! mxv finds the git checkout that holds the directory, names the service
//! by the origin key of its `origin` remote, and reads the checkout's
//! `mxv.toml` and its processes' starmap files through the multiverse
//! library, which holds the one parser of each. It starts nothing, writes
//! nothing and reads no value of any variable, so no variable's value,
//! secret reference, `[secrets.*]` table or password of an origin reaches
//! its output. Commands, images and log patterns print as mxv.toml writes
//! them, because a deployer runs them, so a token typed into one of them
//! is printed.
//!
//! Every check runs before anything prints, so a failure prints no part of
//! a definition.

use std::collections::BTreeSet;
use std::path::Path;
use std::process::ExitCode;

use clap::Args;
use crumbkit::{Call, Document, Prose, Run, ViewFlags};
use multiverse::needs::{self, Refusal};
use multiverse::unit_variables::{UnitVariables, unit_variables};
use multiverse::{Backend as _, Git, MANIFEST_FILE, Manifest, canonical};
use serde::Serialize;

use crate::calls;
use crate::environment::Environment;
use crate::failures::MxvFailure;
use crate::needs::{
    Named, Unnamed, WarningRow, absolute, manifest_warnings, named, starmap_invalid,
};
use crate::run_failures::RunFailure;
use crate::source::{self, SourceFailure};

mod build;
mod document;
mod failure;
#[cfg(test)]
mod tests;
mod text;

pub(crate) use document::Definition;
use document::{KindUsed, Mode, NeedEntry, Provide, Task, UnitEntry};
pub(crate) use failure::DefinitionFailure;
pub use failure::{
    DEFINITION_INCOMPLETE, DEFINITION_NO_ORIGIN, DEFINITION_NOT_A_CHECKOUT, DEFINITION_UNKNOWN_UNIT,
};

/// The document that `mxv definition` prints.
pub(crate) const DEFINITION: Document<Prose<Definition>> = Document::new(
    "mxv",
    "definition",
    1,
    "One checkout's service definition: the service's origin key, its commit, the kinds of service and the needs it uses, its sockets, each process and container with its variables, its tasks, the tables that mxv ignores, and a digest of the definition.",
);

/// Returns the line that the text form of the definition that `args` ask for
/// prints on standard error after it. Its first command keeps what the caller
/// gave, so it prints the same definition. A value that no command line prints
/// stands as its placeholder, such as `--repo <DIR>`.
fn note(args: &DefinitionArgs) -> String {
    let given = |call: Call, id, value: &str| {
        if calls::plain(value) {
            call.value(id, value)
        } else {
            call.arg(id)
        }
    };
    let mut call = Call::new(&["definition"]);
    if let Some(repo) = &args.repo {
        call = given(call, "repo", repo);
    }
    if !args.units.is_empty() {
        call = given(call, "units", &args.units.join(","));
    }
    if args.mode != Mode::Production {
        call = call.value("mode", args.mode.as_str());
    }
    let schema = Call::new(&["schemas", "show"]).value("ids", "mxv/definition/v1");
    format!(
        "{} prints every field, and {} prints the schema.",
        calls::ticked(&call.flag(ViewFlags::JSON_ID)),
        calls::ticked(&schema)
    )
}

/// The arguments of `mxv definition`.
#[derive(Debug, Args)]
pub(crate) struct DefinitionArgs {
    /// A directory inside the git checkout to read, which defaults to the current directory
    #[arg(long, value_name = "DIR")]
    pub(crate) repo: Option<String>,

    /// A process or container to print, given once for each unit, which defaults to every unit
    #[arg(
        long = "unit",
        value_name = "NAME",
        action = clap::ArgAction::Append,
        value_delimiter = ',',
        value_parser = clap::builder::NonEmptyStringValueParser::new()
    )]
    pub(crate) units: Vec<String>,

    /// The starmap mode, local or production, whose unset rule decides each variable's `required` field, which defaults to production
    #[arg(
        long,
        value_name = "MODE",
        value_enum,
        default_value_t = Mode::Production,
        hide_default_value = true,
        hide_possible_values = true
    )]
    pub(crate) mode: Mode,
}

/// Prints the definition of the checkout that `args` names in the format
/// that `output` chooses, and returns the exit code.
pub(crate) fn finish(output: Run, environment: &Environment, args: &DefinitionArgs) -> ExitCode {
    crumbkit::finish(output, DEFINITION, definition(environment, args))
}

/// Returns the definition of the checkout that `args` names.
pub(crate) fn definition(
    environment: &Environment,
    args: &DefinitionArgs,
) -> Result<Prose<Definition>, crumbkit::Error> {
    let dir = absolute(
        environment.current_dir(),
        Path::new(args.repo.as_deref().unwrap_or(".")),
    );
    let shown = dir.display().to_string();
    let around = source::check(environment, &dir)?;
    let Named { root, origin } = named(&dir).map_err(|unnamed| match unnamed {
        Unnamed::NotACheckout => DefinitionFailure::NotACheckout { dir: shown.clone() }.into(),
        Unnamed::NoOrigin(root) => DefinitionFailure::NoOrigin {
            dir: root.display().to_string(),
        }
        .into(),
        Unnamed::OriginNotHosted(root, refusal) => DefinitionFailure::OriginNotHosted {
            dir: root.display().to_string(),
            refusal,
        }
        .into(),
        Unnamed::Failed(error) => error,
    })?;
    let changes = match around {
        None => Git.changes(&root).map_err(MxvFailure::from)?,
        Some(checkout) => {
            let folder = root.canonicalize().unwrap_or_else(|_| root.clone());
            let inside = Git.changes_inside(&checkout, &folder);
            inside
                .map_err(MxvFailure::from)?
                .ok_or_else(|| SourceFailure::inside(&root, &checkout))?
        }
    };
    let read = read_checkout(&root, &shown, args.mode)?;
    let mut definition =
        build::build(&origin, &read, &args.units, args.mode, args.repo.as_deref())?;
    let head = Git.head(&root).map_err(MxvFailure::from)?;
    definition.commit = head.commit;
    definition.dirty = !changes.changed.is_empty() || !changes.unread.is_empty();
    Ok(Prose::new(definition).note(note(args)))
}

/// What `mxv definition` reads from a checkout's files.
#[derive(Debug, Default)]
pub(crate) struct Read {
    /// The manifest, or `None` when the checkout has no mxv.toml.
    pub(crate) manifest: Option<Manifest>,
    /// The `[needs.*]` and `[provides.*]` tables that the parser read.
    pub(crate) declared: needs::Declared,
    /// The tables that the parser refused.
    pub(crate) refusals: Vec<Refusal>,
    /// The tables of mxv.toml that mxv ignores and the mistakes that it
    /// accepts.
    pub(crate) warnings: Vec<WarningRow>,
    /// The variables of each unit, by its name.
    pub(crate) units: std::collections::BTreeMap<String, UnitVariables>,
}

/// Returns what mxv reads from the checkout `root`, with each variable
/// required as its starmap file says in `mode`, which the failures of a
/// starmap file name as `shown`.
fn read_checkout(root: &Path, shown: &str, mode: Mode) -> Result<Read, crumbkit::Error> {
    let Some(manifest) = Manifest::read(root).map_err(RunFailure::manifest)? else {
        return Ok(Read::default());
    };
    let text = Manifest::read_text(&root.join(MANIFEST_FILE))
        .map_err(RunFailure::manifest)?
        .unwrap_or_default();
    let parsed = needs::parse(&text, &|unit| manifest.unit(unit).is_some());
    let units = unit_variables(&manifest, root, mode.starmap())
        .map_err(|unrunnable| starmap_invalid(shown, unrunnable))?;
    let warnings = manifest_warnings(&text, &manifest, root);
    Ok(Read {
        manifest: Some(manifest),
        declared: parsed.declared,
        refusals: parsed.refusals,
        warnings,
        units,
    })
}

/// The fields of a definition that its digest covers: every field except
/// `commit`, `dirty`, `warnings` and the digest itself, so a new commit or
/// a moved warning keeps the digest.
#[derive(Serialize)]
struct Digested<'a> {
    /// The definition's `service`.
    service: &'a str,
    /// The definition's `selection`.
    selection: Option<&'a [String]>,
    /// The definition's `mode`.
    mode: Mode,
    /// The definition's `kinds_used`.
    kinds_used: &'a [KindUsed],
    /// The definition's `needs`.
    needs: &'a [NeedEntry],
    /// The definition's `provides`.
    provides: &'a [Provide],
    /// The definition's `units`.
    units: &'a [UnitEntry],
    /// The definition's `tasks`.
    tasks: &'a [Task],
    /// The definition's `checkout_needs`.
    checkout_needs: &'a [String],
}

/// Returns the digest of `definition`: the SHA-256 of the canonical JSON
/// of the fields that [`Digested`] names.
fn digest(definition: &Definition) -> String {
    let digested = Digested {
        service: &definition.service,
        selection: definition.selection.as_deref(),
        mode: definition.mode,
        kinds_used: &definition.kinds_used,
        needs: &definition.needs,
        provides: &definition.provides,
        units: &definition.units,
        tasks: &definition.tasks,
        checkout_needs: &definition.checkout_needs,
    };
    // Every number of the document is a u16 or a u32, and every map has
    // string keys, so canonical JSON writes all of it and the digest cannot
    // fail. A failure would leave the digest empty, which the tests of the
    // command would see.
    canonical::digest_of(&digested).unwrap_or_default()
}

/// Returns the names in `given`, sorted, each once.
fn sorted(given: &[impl ToString]) -> Vec<String> {
    given
        .iter()
        .map(ToString::to_string)
        .collect::<BTreeSet<String>>()
        .into_iter()
        .collect()
}
