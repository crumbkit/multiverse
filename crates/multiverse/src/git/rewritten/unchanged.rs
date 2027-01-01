//! Which unchanged files of a checkout git can check out with other line endings
//! or another encoding than they hold. git status calls such a file clean.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use super::{CONVERTING, FILTER, attributes, is_file};
use crate::error::Error;
use crate::git::status::listed_paths;
use crate::git::{LOCAL_DEADLINE, run, trimmed};

/// What the configuration that a checkout reads says about line endings.
pub(super) struct Endings {
    /// Whether git converts the files without an attribute too.
    pub(super) by_default: bool,
    /// Whether git writes CRLF where no attribute names the line ending.
    pub(super) crlf: bool,
}

impl Endings {
    /// Reads the configuration of `checkout`.
    pub(super) fn of(checkout: &Path) -> Result<Self, Error> {
        // git reads a key without a value as true, and prints it empty.
        let value = |key: &str| -> Result<String, Error> {
            let found = run(checkout, ["config", "--get", key], "config", LOCAL_DEADLINE)?;
            if !found.status.success() {
                return Ok("false".to_owned());
            }
            let value = trimmed(&found.stdout).to_ascii_lowercase();
            Ok(if value.is_empty() {
                "true".to_owned()
            } else {
                value
            })
        };
        let automatic = value("core.autocrlf")?;
        let by_default = !["false", "no", "off", "0"].contains(&automatic.as_str());
        Ok(Self {
            crlf: (by_default && automatic != "input") || value("core.eol")? == "crlf",
            by_default,
        })
    }
}

/// The attributes of one file that make git convert it.
#[derive(Default)]
pub(super) struct Rules {
    /// The value of `text`, or of its older name `crlf`.
    pub(super) text: Option<String>,
    /// The value of `eol`.
    pub(super) eol: Option<String>,
    /// Whether `ident` or `working-tree-encoding` applies.
    pub(super) encoded: bool,
    /// Whether a filter applies that the configuration defines.
    pub(super) filtered: bool,
}

/// Returns the [`Rules`] of each of `paths` in `checkout` that has any.
pub(super) fn rules_of(
    checkout: &Path,
    paths: &[String],
    defined: &BTreeSet<String>,
) -> Result<BTreeMap<String, Rules>, Error> {
    let mut found: BTreeMap<String, Rules> = BTreeMap::new();
    for (path, attribute, value) in attributes(checkout, paths, &CONVERTING)? {
        let rules = found.entry(path).or_default();
        match attribute.as_str() {
            "text" => rules.text = Some(value),
            "crlf" => rules.text = rules.text.take().or(Some(value)),
            // git ignores any other value, and `-eol`.
            "eol" => rules.eol = Some(value).filter(|eol| ["lf", "crlf"].contains(&eol.as_str())),
            FILTER => rules.filtered = defined.contains(&value),
            _ => rules.encoded |= value != "unset",
        }
    }
    Ok(found)
}

/// Returns each file of `tracked`, unchanged files of `checkout`, that git can
/// check out with other bytes than it holds, by its attributes `rules` and by
/// the line endings of the file and of its stored version, which git reads in
/// one listing. Where both have the same line endings and git writes no other
/// ones, the bytes are the same, so an LF file under `text=auto` is no candidate.
pub(super) fn unchanged_candidates(
    checkout: &Path,
    tracked: &[String],
    rules: &BTreeMap<String, Rules>,
    endings: &Endings,
) -> Result<Vec<String>, Error> {
    let none = Rules::default();
    let of = |path: &String| rules.get(path).unwrap_or(&none);
    let reached = |path: &&String| {
        let rules = of(path);
        rules.text.as_deref() != Some("unset")
            && (endings.by_default || rules.text.is_some() || rules.eol.is_some())
    };
    let reached: BTreeSet<&String> = tracked.iter().filter(reached).collect();
    let mut found: BTreeSet<&String> = tracked.iter().filter(|path| of(path).encoded).collect();
    if !reached.is_empty() {
        for line in listed_paths(checkout, &["ls-files", "--eol", "-z"])? {
            let Some((info, path)) = line.split_once('\t') else {
                continue;
            };
            let Some(path) = reached.get(&path.to_owned()) else {
                continue;
            };
            let field = |name: &str| {
                let mut fields = info.split_whitespace();
                fields.find_map(|field| field.strip_prefix(name))
            };
            let (stored, held) = (field("i/"), field("w/"));
            let rules = of(path);
            let automatic =
                rules.eol.is_none() && rules.text.as_deref().is_none_or(|text| text == "auto");
            let crlf = rules
                .eol
                .as_deref()
                .map_or(endings.crlf, |eol| eol == "crlf");
            let same = match held {
                Some("none") => true,
                Some("lf") => !crlf,
                // git leaves a binary file, and one stored with a CR, alone.
                _ => automatic,
            };
            if stored != held || !same {
                found.insert(path);
            }
        }
    }
    let candidates = found.into_iter().filter(|path| !of(path).filtered);
    Ok(candidates
        .filter(|path| is_file(checkout, path))
        .cloned()
        .collect())
}
