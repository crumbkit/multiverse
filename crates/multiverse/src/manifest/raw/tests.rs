use std::collections::BTreeSet;
use std::path::Path;

use jsonschema::Validator;
use schemars::JsonSchema as _;
use serde_json::{Map, Value};

use super::{ManifestFile, RawManifest};
use crate::manifest::top_level::{OWN_KEYS, RENAMED_TABLES};
use crate::manifest::workspace_table::WorkspaceFile;
use crate::manifest::{Manifest, ManifestError, ManifestProblem};
use crate::needs::{NEED_KEYS, PROVIDE_KEYS};

/// A manifest that holds each table of the schema.
const EVERY_TABLE: &str = r#"
version = 1
ports = ["web", "cache"]
routes = ["web"]
disposable = ["web/test-results/"]
clone_on_new = ["web/.yarn/"]

[processes.web]
argv = ["npm", "run", "dev"]
ports = { PORT = "web" }
listen = "web"
ready = { timeout_seconds = 120 }
depends_on = ["cache"]
needs = ["store", "jobs", "identity"]
permissions = { write = ["target"], listen = ["web"], connect = ["cache"] }

[processes.cache]
argv = ["true"]
ports = { PORT = "cache" }
listen = "cache"
ready = { port = "cache" }

[service.store]
kind = "dynamodb"
tables.inbox = { hash = "pk:S", indexes.by-owner = { hash = "owner:S" } }

[service.jobs]
kind = "sqs"
queues.jobs = {}

[service.identity]
kind = "sts"
roles.orders-account = {}

[tasks.test]
argv = ["cargo", "test"]

[secrets.aws]
check = ["aws", "sts", "get-caller-identity"]
sign_in = "aws sso login"

[needs.dispatcher-http]
repo = "github.com/acme/dispatcher"
from = "http"

[provides.web-socket]
kind = "socket"
unit = "web"
path = "run/web.sock"

[deployed.auth.consumers."app/web"]
AUTH_URL = { url = "https://auth.acme.example" }

[workspace]
repos = ["github.com/acme/auth"]
"#;

/// The key that no table has.
const UNKNOWN: &str = "zz-unknown";

fn schema() -> Value {
    ManifestFile::json_schema(&mut schemars::SchemaGenerator::default()).to_value()
}

/// Returns the TOML text `text` as the JSON value that a schema reads.
fn value(text: &str) -> Value {
    serde_json::to_value(toml::from_str::<toml::Table>(text).unwrap()).unwrap()
}

/// Checks that the schema agrees with `result`, what the parser made of
/// `text`: it accepts a manifest that the parser accepts, and refuses one
/// for whose key the parser has no meaning. It says nothing about a value
/// that only the parser refuses, or a refused table of `needs` or
/// `provides`, which the parser reports as a warning.
pub(crate) fn agrees(text: &str, result: &Result<Manifest, ManifestError>) {
    thread_local! {
        static VALIDATOR: Validator = jsonschema::validator_for(&schema()).unwrap();
    }
    let faults = || -> Vec<String> {
        let value = value(text);
        VALIDATOR.with(|validator| {
            validator
                .iter_errors(&value)
                .map(|fault| format!("{}: {fault}", fault.instance_path()))
                .collect()
        })
    };
    match result {
        Ok(_) if crate::needs::parse(text, &|_| true).refusals.is_empty() => {
            assert_eq!(faults(), [""; 0], "the parser accepts:\n{text}");
        }
        Err(ManifestError {
            problem: ManifestProblem::UnknownKey { .. } | ManifestProblem::Reserved { .. },
            ..
        }) => assert!(!faults().is_empty(), "the schema accepts:\n{text}"),
        _ => {}
    }
}

/// A table of a manifest whose keys the schema closes: where it stands in
/// the schema, its path in the manifest, and the keys that the schema gives
/// it.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Closed {
    /// The path in the schema, with `*` for each name that a person gives.
    place: String,
    /// The keys on the way to it in the manifest.
    path: Vec<String>,
    /// The names of its properties.
    keys: BTreeSet<String>,
}

/// Adds each closed table of `schema` at `place` to `found`. With a
/// `value`, it adds only the tables that the value holds, with their paths.
fn closed(
    schema: &Value,
    value: Option<&Value>,
    place: &str,
    path: &[String],
    found: &mut Vec<Closed>,
) {
    let empty = Map::new();
    let properties = schema["properties"].as_object().unwrap_or(&empty);
    if schema["additionalProperties"] == false {
        found.push(Closed {
            place: place.to_owned(),
            path: path.to_vec(),
            keys: properties.keys().cloned().collect(),
        });
    }
    let mut below = |name: &str, key: &str, schema: &Value, value: Option<&Value>| {
        let path: Vec<String> = path.iter().cloned().chain([key.to_owned()]).collect();
        closed(schema, value, &format!("{place}/{name}"), &path, found);
    };
    for (name, property) in properties {
        match value {
            None => below(name, name, property, None),
            Some(value) => {
                if let Some(value) = value.get(name) {
                    below(name, name, property, Some(value));
                }
            }
        }
    }
    let entry = &schema["additionalProperties"];
    if entry.is_object() && !place.is_empty() {
        match value {
            None => below("*", "*", entry, None),
            Some(value) => {
                for (key, value) in value.as_object().unwrap() {
                    below("*", key, entry, Some(value));
                }
            }
        }
    }
}

/// Returns `text` with the key [`UNKNOWN`] in the table at `path`.
fn with_unknown_key(text: &str, path: &[String]) -> String {
    let mut root: toml::Table = toml::from_str(text).unwrap();
    let mut table = &mut root;
    for key in path {
        table = table[key].as_table_mut().unwrap();
    }
    table.insert(UNKNOWN.to_owned(), toml::Value::Integer(1));
    toml::to_string(&root).unwrap()
}

/// Returns the keys that the parser reads in the table at `path` of
/// [`EVERY_TABLE`]. serde names them when it refuses a key.
fn read_by_the_parser(path: &[String]) -> BTreeSet<String> {
    let own = |keys: &[&str]| keys.iter().map(|key| (*key).to_owned()).collect();
    match path.first().map(String::as_str) {
        Some("needs") => return own(NEED_KEYS),
        Some("provides") => return own(PROVIDE_KEYS),
        _ => {}
    }
    let text = with_unknown_key(EVERY_TABLE, path);
    let refused = if path == ["workspace"] {
        toml::from_str::<WorkspaceFile>(&text).err()
    } else {
        toml::from_str::<RawManifest>(&text).err()
    };
    let Some(error) = refused else {
        panic!("the parser accepts an unknown key in {path:?}");
    };
    let message = error.message();
    if message == format!("unknown field `{UNKNOWN}`, there are no fields") {
        return BTreeSet::new();
    }
    let known = message
        .strip_prefix(&format!("unknown field `{UNKNOWN}`, expected "))
        .unwrap_or_else(|| panic!("{path:?}: {message}"));
    known
        .split('`')
        .skip(1)
        .step_by(2)
        .map(str::to_owned)
        .collect()
}

#[test]
fn each_table_of_the_schema_has_the_keys_that_the_parser_reads() {
    let schema = schema();
    let mut all = Vec::new();
    closed(&schema, None, "", &[], &mut all);
    let mut held = Vec::new();
    closed(&schema, Some(&value(EVERY_TABLE)), "", &[], &mut held);
    let places = |tables: &[Closed]| -> BTreeSet<String> {
        tables.iter().map(|table| table.place.clone()).collect()
    };
    assert_eq!(places(&held), places(&all), "EVERY_TABLE lacks a table");
    assert_eq!(all.len(), 15, "{all:#?}");

    let mut differ = Vec::new();
    for table in held {
        let read = read_by_the_parser(&table.path);
        for key in table.keys.symmetric_difference(&read) {
            differ.push(format!("{}/{key}", table.place));
        }
    }
    assert_eq!(
        differ, [""; 0],
        "only the schema or only the parser has these"
    );
}

#[test]
fn the_top_level_keys_of_the_schema_are_the_ones_that_the_parser_reads() {
    let schema = schema();
    let keys: BTreeSet<&str> = schema["properties"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    let read: BTreeSet<&str> = OWN_KEYS.iter().copied().collect();
    assert_eq!(keys, read);
}

#[test]
fn the_schema_and_the_parser_refuse_an_unknown_key_in_each_table() {
    agrees(EVERY_TABLE, &parse(EVERY_TABLE));
    assert_eq!(
        parse(EVERY_TABLE).unwrap().warnings,
        [
            "\"/repo/mxv.toml\":15: `[processes.web.permissions]` is ignored because mxv no longer sandboxes host processes"
        ]
    );
    let mut held = Vec::new();
    closed(&schema(), Some(&value(EVERY_TABLE)), "", &[], &mut held);
    let validator = jsonschema::validator_for(&schema()).unwrap();
    for table in held {
        let text = with_unknown_key(EVERY_TABLE, &table.path);
        assert!(!validator.is_valid(&value(&text)), "{}", table.place);
        match parse(&text) {
            Err(error) => assert_eq!(
                error.problem,
                ManifestProblem::UnknownKey {
                    key: Some(UNKNOWN.to_owned())
                },
                "{}",
                table.place
            ),
            Ok(manifest) => assert!(
                manifest.warnings.iter().any(|told| told.contains(UNKNOWN)),
                "{}: {:?}",
                table.place,
                manifest.warnings
            ),
        }
    }
}

#[test]
fn the_schema_refuses_each_top_level_key_that_the_parser_refuses() {
    let validator = jsonschema::validator_for(&schema()).unwrap();
    for key in ["permissions", "actions", "containers"]
        .iter()
        .chain(RENAMED_TABLES)
    {
        assert!(
            !validator.is_valid(&value(&format!("[{key}.a]\nb = 1\n"))),
            "{key}"
        );
    }
    for text in [
        "prots = [\"web\"]\n",
        "app = 1\n",
        "app = []\n",
        "app = [1]\n",
    ] {
        assert!(parse(text).is_err(), "{text}");
        assert!(!validator.is_valid(&value(text)), "{text}");
    }
    for text in ["[app]\nname = \"a\"\n", "[[release]]\nchannel = \"beta\"\n"] {
        assert!(parse(text).is_ok(), "{text}");
        assert!(validator.is_valid(&value(text)), "{text}");
    }
}

#[test]
fn each_key_of_the_schema_has_a_description() {
    fn walk(schema: &Value, place: &str, bare: &mut Vec<String>) {
        for (name, property) in schema["properties"].as_object().into_iter().flatten() {
            let place = format!("{place}/{name}");
            if property["description"].as_str().is_none_or(str::is_empty) {
                bare.push(place.clone());
            }
            walk(property, &place, bare);
        }
        walk_entries(schema, place, bare);
    }
    fn walk_entries(schema: &Value, place: &str, bare: &mut Vec<String>) {
        if schema["additionalProperties"].is_object() {
            walk(&schema["additionalProperties"], &format!("{place}/*"), bare);
        }
    }
    let mut bare = Vec::new();
    walk(&schema(), "", &mut bare);
    assert_eq!(bare, [""; 0]);
}

fn parse(text: &str) -> Result<Manifest, ManifestError> {
    Manifest::parse(text, Path::new("/repo/mxv.toml"))
}
