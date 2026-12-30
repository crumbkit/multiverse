//! The row that `mxv new` and `mxv add` print for the workspace they made.

use std::path::Path;

use crumbkit::{Children, Row, Style};
use multiverse::{Checkout, Cloned, MANIFEST_FILE, Workspace};
use schemars::JsonSchema;
use serde::Serialize;

use super::{ManifestRow, PlacedRow, joined, stable_id};
use crate::environment::Root;

/// The workspace that `new` created, or would create on a dry run, and the
/// ignored directories that it cloned into the checkout.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct NewRow {
    /// The workspace and the root.
    #[serde(flatten)]
    placed: PlacedRow,
    /// The workspace's stable id: 32 lowercase hex digits that mxv mints
    /// when it creates the workspace and never changes. Null for a record
    /// that an mxv before stable ids wrote and no mxv has written since, and
    /// in a dry run of `new`, which mints no id.
    id: Option<String>,
    /// Each ignored directory of the repository that `new` cloned into the
    /// checkout, or would clone on a dry run, with the checkout's name in
    /// front, such as `app: web/node_modules/`. A clone shares its disk
    /// with the repository's copy until a file in either changes.
    cloned: Vec<String>,
    /// Why `new` cloned fewer directories than the globs name, such as a
    /// file system that cannot clone, or null. `new` never copies the
    /// directories in full.
    clone_warning: Option<String>,
    /// The file that `new` copied into the workspace manifest: the
    /// `--manifest` file, or the template whose `[template]` table lists
    /// the repository's origin, or null when it copied none.
    manifest_from: Option<String>,
    /// The committed file whose `[workspace]` table lists the repositories
    /// after the first, as `<origin>@<commit>:mxv.toml` with the commit that
    /// mxv read, or null without the `--from` of `new`.
    listed_by: Option<String>,
    /// The origin of each repository that the table lists, on a dry run of
    /// `new --from`. mxv asked none of them for anything, so it has not
    /// checked that one exists or that it can be fetched, and `base` is
    /// empty in its entry of `checkouts`. Null on any other run.
    unchecked: Option<Vec<String>>,
    /// The repository of each checkout that `new` got from a word that is no
    /// origin, with the checkout's name in front, such as
    /// `app: github.com/acme/app` for the word `app`: its origin, or its path
    /// when it has none. Null when there is no such word.
    origins: Option<Vec<String>>,
    /// The sentences, joined with `; `, for each template that `new`
    /// skipped because it cannot use it, and for each table of the copied
    /// manifest that mxv ignores although its name is close to one of
    /// mxv's own, for each mistake in it that mxv accepts, such as a
    /// `{port.<name>}` that a program receives as text, and the one of
    /// `add` when it left `AGENTS.md` as it is, so that the file does not
    /// list the new checkout, or null.
    warnings: Option<String>,
    /// The notes, joined with a space, for each checkout whose origin held
    /// sign-in details, which may be a user name, a password or a token.
    /// mxv left them out of the clone's copy of the origin, so git uses the
    /// person's credential helper or asks the person when a fetch or a push
    /// in the clone needs them. Each note ends with a full stop. Null when
    /// mxv left none out, and on a dry run.
    notes: Option<String>,
}

impl Row for NewRow {
    const COLUMNS: &'static [&'static str] = &[
        "name",
        "branch",
        "path",
        "root",
        "root_source",
        "ports",
        "cloned",
        "clone_warning",
        "manifest",
        "manifest_from",
        "listed_by",
        "unchecked",
        "origins",
        "warnings",
    ];
    // Each column after the path is empty unless the run chose something for
    // the caller, or could not do what the caller asked for.
    const TEXT_COLUMNS: &'static [&'static str] = &[
        "name",
        "branch",
        "path",
        "clone_warning",
        "manifest_from",
        "listed_by",
        "unchecked",
        "origins",
        "warnings",
    ];
    const LONG_COLUMNS: &'static [&'static str] = &["id", "kind", "manifest_path", "repositories"];
    // A person copies the name into the next command, and the path is where
    // the work starts.
    const UNCUT_COLUMNS: &'static [&'static str] = &["name", "path"];
    // A fitted table cuts a long cell, so `new` and `add` print each note on
    // standard error, and no column holds them. crumbkit's `--json` holds
    // the children field beside the columns, and the field is one string, so
    // crumbkit prints no child line for it.
    const CHILDREN: Option<Children<Self>> = Some(
        Children::field("notes")
            .help("none. mxv prints each note on its own line on standard error."),
    );

    fn cell_style(&self, column: &str) -> Option<Style> {
        matches!(column, "name" | "path").then_some(Style::Emphasis)
    }
}

/// Reports whether `checkout` holds an `mxv.toml`: in the checkout once it
/// exists, or else, on a dry run, in the person's repository. A checkout made
/// from an origin has no repository of the person's, so its dry run finds
/// none.
fn has_manifest(checkout: &Checkout) -> bool {
    checkout.path.join(MANIFEST_FILE).is_file()
        || checkout
            .working_source()
            .is_some_and(|source| source.join(MANIFEST_FILE).is_file())
}

impl NewRow {
    /// Returns the row of `workspace` with `root`, the root that the run
    /// used, and the directories that `cloned` names.
    ///
    /// `copied` is the file that `new` copied into the workspace manifest,
    /// if any. A dry run writes no file, so the row then names the manifest
    /// that the workspace would read: the workspace manifest when `new`
    /// would copy one, or else the repository's `mxv.toml` when the
    /// repository has one.
    pub(crate) fn new(
        workspace: &Workspace,
        root: &Root,
        cloned: Cloned,
        copied: Option<&Path>,
    ) -> Self {
        let mut placed = PlacedRow::new(workspace, root);
        if workspace.has_several_checkouts() {
            // A dry run writes no file, so the row names the files that
            // the merged manifest would read.
            let mut paths: Vec<std::path::PathBuf> = Vec::new();
            if copied.is_some() {
                paths.push(workspace.manifest_file());
            }
            for checkout in &workspace.checkouts {
                if has_manifest(checkout) {
                    paths.push(checkout.path.join(MANIFEST_FILE));
                }
            }
            placed.manifest = if paths.is_empty() {
                ManifestRow::None
            } else {
                ManifestRow::Merged
            };
            placed.manifest_path = paths.first().map(|path| path.display().to_string());
            placed.manifest_paths = paths
                .iter()
                .map(|path| path.display().to_string())
                .collect();
        } else if copied.is_some() {
            placed.manifest = ManifestRow::Workspace;
            placed.manifest_path = Some(workspace.manifest_file().display().to_string());
            placed.manifest_paths = placed.manifest_path.iter().cloned().collect();
        } else if placed.manifest == ManifestRow::None
            && let Some(checkout) = workspace.manifest_checkout()
            && has_manifest(checkout)
        {
            placed.manifest = ManifestRow::Repository;
            placed.manifest_path = Some(checkout.path.join(MANIFEST_FILE).display().to_string());
            placed.manifest_paths = placed.manifest_path.iter().cloned().collect();
        }
        Self {
            placed,
            id: stable_id(workspace),
            cloned: cloned.paths,
            clone_warning: cloned.warning,
            manifest_from: copied.map(|path| path.display().to_string()),
            listed_by: None,
            unchecked: None,
            origins: None,
            warnings: None,
            notes: None,
        }
    }

    /// Returns the row with `file`, the committed file whose table lists
    /// repositories, and with `unchecked`, the origins that a dry run did not
    /// ask.
    pub(crate) fn with_listing(
        mut self,
        file: Option<String>,
        unchecked: Option<Vec<String>>,
    ) -> Self {
        self.listed_by = file;
        self.unchecked = unchecked;
        self
    }

    /// Returns the row with `origins`, each as `<checkout>: <origin>`.
    pub(crate) fn with_origins(mut self, origins: Vec<String>) -> Self {
        self.origins = (!origins.is_empty()).then_some(origins);
        self
    }

    /// Returns the row with `warnings`.
    pub(crate) fn with_warnings(mut self, warnings: &[String]) -> Self {
        self.warnings = joined(warnings);
        self
    }

    /// Returns the row with `notes`.
    pub(crate) fn with_notes(mut self, notes: &[String]) -> Self {
        self.notes = (!notes.is_empty()).then(|| notes.join(" "));
        self
    }
}
