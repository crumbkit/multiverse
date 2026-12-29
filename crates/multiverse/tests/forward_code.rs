//! The check that [`RELAY_CODE`] is the SHA-256 of the relay's inputs, so a
//! relay from before a change to one of them never reports the code of the mxv
//! that holds the change.
//!
//! The inputs are the source that the relay runs and the source that installs
//! it, the name, version, source and checksum of each crate that the relay
//! uses, the Rust version, the release profile and [`REVISION`]. SECURITY.md
//! names what they leave out.
//!
//! A second test reads the relay's source as text and fails when it names a
//! module or a crate that is no input, or gives a module another file with a
//! `path` attribute. It does not see:
//!
//! - a path that a macro of another crate builds;
//! - a macro that `#[macro_use]` brings in and that the relay calls by its bare
//!   name;
//! - what `include_str!`, `include_bytes!`, `env!` and `option_env!` take from
//!   another file or from the environment of the build;
//! - a method of a relay type whose `impl` stands in another file;
//! - a change in the `lib.rs` of multiverse or phase, such as a `path`
//!   attribute on a module of the relay or another function behind an exported
//!   name.

#![cfg(test)]
#![expect(
    clippy::disallowed_methods,
    reason = "the tests read the sources and the lock file that the relay is built from"
)]

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::PathBuf;

use multiverse::forward::{RELAY_CODE, digest_of};

/// A person raises this to ask everyone to install the forwarder again for a
/// cause that no other input holds, such as a fault of the linker that built a
/// release.
const REVISION: u32 = 1;

/// The source that the installed relay runs: each file with the path of its
/// module, whose first word is the crate.
const RELAY: [(&str, &str); 7] = [
    ("crates/mxv/src/forward_main.rs", "mxv_forward"),
    (
        "crates/multiverse/src/forward/main.rs",
        "multiverse::forward::main",
    ),
    (
        "crates/multiverse/src/forward/relay.rs",
        "multiverse::forward::relay",
    ),
    (
        "crates/multiverse/src/forward/relay/socket_dir.rs",
        "multiverse::forward::relay::socket_dir",
    ),
    ("crates/multiverse/src/clock.rs", "multiverse::clock"),
    (
        "crates/multiverse/src/printable.rs",
        "multiverse::printable",
    ),
    ("crates/phase/src/printable.rs", "phase::printable"),
];

/// The source that decides what an install leaves on the Mac.
const INSTALL: [&str; 3] = [
    "crates/multiverse/src/forward.rs",
    "crates/multiverse/src/forward/install.rs",
    "crates/multiverse/src/forward/install/checks.rs",
];

/// What a file of [`RELAY`] may name although it lies outside those files and
/// the crates of [`locked`]: the file, the path, and why a change behind the
/// path cannot change the relay.
const ALLOWED: [(&str, &str, &str); 9] = [
    (
        "crates/mxv/src/forward_main.rs",
        "multiverse::forward::run",
        "forward.rs exports it from forward/main.rs",
    ),
    (
        "crates/multiverse/src/forward/main.rs",
        "multiverse::forward::code::RELAY_CODE",
        "it is the value that this test checks",
    ),
    (
        "crates/multiverse/src/forward/main.rs",
        "multiverse::forward::install",
        "only `install` and `uninstall` reach it, which run from the new helper",
    ),
    (
        "crates/multiverse/src/forward/main.rs",
        "multiverse::store",
        "only `install` reaches it, which runs from the new helper",
    ),
    (
        "crates/multiverse/src/printable.rs",
        "phase::each_in_quotes",
        "phase exports it from its printable.rs",
    ),
    (
        "crates/multiverse/src/printable.rs",
        "phase::in_quotes",
        "phase exports it from its printable.rs",
    ),
    (
        "crates/multiverse/src/printable.rs",
        "phase::printable",
        "phase exports it from its printable.rs",
    ),
    (
        "crates/multiverse/src/printable.rs",
        "serde",
        "only `read_json` uses it, which REFUSED keeps out of the relay",
    ),
    (
        "crates/multiverse/src/printable.rs",
        "serde_json",
        "only `read_json` uses it, which REFUSED keeps out of the relay",
    ),
];

/// A function of a file of [`RELAY`] that reaches crates which are no input,
/// so the relay may not call it.
const REFUSED: &str = "multiverse::printable::read_json";

/// Everything that the relay code is computed from.
#[derive(Clone)]
struct Inputs {
    /// The name and the text of each source file.
    sources: Vec<(String, String)>,
    /// The text of `Cargo.lock`.
    lock: String,
    /// The text of `rust-toolchain.toml`.
    toolchain: String,
    /// The text of the workspace's `Cargo.toml`.
    manifest: String,
    /// [`REVISION`].
    revision: u32,
}

impl Inputs {
    /// Reads the inputs of this checkout.
    fn read() -> Self {
        Self {
            sources: RELAY
                .iter()
                .map(|(file, _)| *file)
                .chain(INSTALL)
                .map(|file| (file.to_owned(), text_of(file)))
                .collect(),
            lock: text_of("Cargo.lock"),
            toolchain: text_of("rust-toolchain.toml"),
            manifest: text_of("Cargo.toml"),
            revision: REVISION,
        }
    }

    /// Returns the SHA-256 over each input's name, length and content, in a
    /// fixed order.
    fn digest(&self) -> String {
        let mut entries = self.sources.clone();
        for package in locked(&self.lock) {
            entries.push(("Cargo.lock".to_owned(), package));
        }
        let channel = parsed(&self.toolchain)["toolchain"]["channel"]
            .as_str()
            .unwrap()
            .to_owned();
        entries.push(("rust-toolchain.toml".to_owned(), channel));
        let mut settings = BTreeSet::new();
        flatten(
            "profile.release",
            &parsed(&self.manifest)["profile"]["release"],
            &mut settings,
        );
        for setting in settings {
            entries.push(("Cargo.toml".to_owned(), setting));
        }
        entries.push(("REVISION".to_owned(), self.revision.to_string()));
        let mut framed = String::new();
        for (name, content) in entries {
            writeln!(framed, "{name}\n{}\n{content}", content.len()).unwrap();
        }
        digest_of(framed.as_bytes())
    }
}

/// Returns the root of the repository.
fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Returns the text of `file`, a path below the root of the repository.
fn text_of(file: &str) -> String {
    std::fs::read_to_string(root().join(file)).unwrap_or_else(|error| panic!("{file}: {error}"))
}

/// Returns `text` as a TOML table.
fn parsed(text: &str) -> toml::Table {
    text.parse().unwrap()
}

/// Adds each setting below `value` to `settings` as `<path> = <value>`.
fn flatten(path: &str, value: &toml::Value, settings: &mut BTreeSet<String>) {
    if let Some(table) = value.as_table() {
        for (key, value) in table {
            flatten(&format!("{path}.{key}"), value, settings);
        }
    } else {
        settings.insert(format!("{path} = {value}"));
    }
}

/// Returns the entry in `lock` of the `rustix` that multiverse uses and of
/// everything that it depends on, as `<name> <version> <source> <checksum>`,
/// without the crates that only Windows builds. A crate from a folder has no
/// source and no checksum, and one from a git repository has no checksum.
fn locked(lock: &str) -> BTreeSet<String> {
    let table = parsed(lock);
    let packages = table["package"].as_array().unwrap();
    // Cargo.lock names a dependency by its name alone, and adds the version
    // when it holds several of that name.
    let find = |dependency: &str| {
        let mut words = dependency.split(' ');
        let (name, version) = (words.next(), words.next());
        let mut matching = packages.iter().filter(|package| {
            package["name"].as_str() == name
                && (version.is_none() || package["version"].as_str() == version)
        });
        let package = matching.next().unwrap();
        assert!(
            matching.next().is_none(),
            "Cargo.lock holds several packages for {dependency}"
        );
        package
    };
    let dependencies = |package: &toml::Value| -> Vec<String> {
        package
            .get("dependencies")
            .and_then(toml::Value::as_array)
            .into_iter()
            .flatten()
            .map(|dependency| dependency.as_str().unwrap().to_owned())
            .collect()
    };
    let mut wanted = dependencies(find("multiverse"));
    wanted.retain(|dependency| dependency.split(' ').next() == Some("rustix"));
    assert_eq!(wanted.len(), 1, "multiverse depends on one rustix");
    let mut found = BTreeSet::new();
    while let Some(dependency) = wanted.pop() {
        if dependency.starts_with("windows") {
            continue;
        }
        let package = find(&dependency);
        let entry: Vec<&str> = ["name", "version", "source", "checksum"]
            .into_iter()
            .filter_map(|key| package.get(key)?.as_str())
            .collect();
        if found.insert(entry.join(" ")) {
            wanted.extend(dependencies(package));
        }
    }
    found
}

/// A part of Rust source that a path is made of.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Token {
    /// An identifier, a keyword or a number.
    Word(String),
    /// `::`.
    Colons,
    /// Any other character that is no blank.
    Mark(char),
}

/// Splits `source` into tokens, without its comments and literals.
fn tokens(source: &str) -> Vec<Token> {
    let text: Vec<char> = source.chars().collect();
    let past = |from: usize, end: char| {
        let mut at = from;
        while text[at] != end {
            at += if text[at] == '\\' { 2 } else { 1 };
        }
        at + 1
    };
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(&character) = text.get(at) {
        let next = text.get(at + 1).copied();
        at = match (character, next) {
            ('/', Some('/')) => {
                let rest = text[at..].iter().position(|character| *character == '\n');
                rest.map_or(text.len(), |length| at + length)
            }
            ('/', Some('*')) => panic!("this test reads no block comment"),
            ('"', _) => past(at + 1, '"'),
            ('\'', Some('\\')) => past(at + 1, '\''),
            ('\'', _) if text.get(at + 2) == Some(&'\'') => at + 3,
            (':', Some(':')) => {
                found.push(Token::Colons);
                at + 2
            }
            _ if character.is_alphanumeric() || character == '_' => {
                let word: String = text[at..]
                    .iter()
                    .take_while(|character| character.is_alphanumeric() || **character == '_')
                    .collect();
                let end = at + word.chars().count();
                assert!(
                    !(matches!(word.as_str(), "r" | "br" | "cr")
                        && matches!(text.get(end), Some('"' | '#'))),
                    "this test reads no raw string and no raw identifier"
                );
                assert!(
                    !matches!(word.as_str(), "extern" | "include" | "macro_rules"),
                    "this test cannot follow `{word}`"
                );
                found.push(Token::Word(word));
                end
            }
            _ => {
                if !character.is_whitespace() {
                    found.push(Token::Mark(character));
                }
                at + 1
            }
        };
    }
    found
}

/// What stands for a `path` attribute among the paths of a file. It is no input.
const PATH_ATTRIBUTE: &str = "#[path]";

/// A path that a file names, as its words.
type Words = Vec<String>;

/// Reads the `use` tree at `at`, whose paths start with `prefix`, up to the
/// mark after it, and adds each path to `found` with the name that it binds.
fn use_tree(tokens: &[Token], at: &mut usize, prefix: &[String], found: &mut Vec<(String, Words)>) {
    let mut path = prefix.to_vec();
    let mut name = None;
    loop {
        match &tokens[*at] {
            Token::Colons => *at += 1,
            Token::Word(word) if word == "as" => {
                let Token::Word(alias) = &tokens[*at + 1] else {
                    panic!("`as` stands before no name");
                };
                name = Some(alias.clone());
                *at += 2;
            }
            Token::Word(word) => {
                path.push(word.clone());
                *at += 1;
            }
            Token::Mark('{') => {
                *at += 1;
                while tokens[*at] != Token::Mark('}') {
                    use_tree(tokens, at, &path, found);
                    if tokens[*at] == Token::Mark(',') {
                        *at += 1;
                    }
                }
                *at += 1;
                return;
            }
            Token::Mark(',' | '}' | ';') => break,
            Token::Mark(other) => panic!("this test reads no `{other}` in a `use`"),
        }
    }
    if path.len() > 1 && path.last().is_some_and(|word| word == "self") {
        path.pop();
    }
    let name = name.unwrap_or_else(|| path.last().unwrap().clone());
    found.push((name, path));
}

/// Returns each path that `source` names, as its words: the names that its
/// `use` and `mod` items bind, and the other paths. A `path` attribute, which
/// gives a module another file, counts as the path [`PATH_ATTRIBUTE`]. The unit
/// tests of the file are left out, because the relay does not hold them.
fn paths_in(source: &str) -> (Vec<(String, Words)>, Vec<Words>) {
    // Clippy refuses an item after a test module, so the rest is all tests.
    let source = source
        .split_once("#[cfg(test)]\nmod tests {")
        .map_or(source, |(code, _)| code);
    let tokens = tokens(source);
    let (mut bound, mut named) = (Vec::new(), Vec::new());
    let mut at = 0;
    while at < tokens.len() {
        match (&tokens[at], tokens.get(at + 1)) {
            (Token::Word(word), Some(Token::Word(_) | Token::Colons)) if word == "use" => {
                at += 1;
                use_tree(&tokens, &mut at, &[], &mut bound);
            }
            (Token::Word(word), Some(Token::Word(module))) if word == "mod" => {
                if module != "tests" {
                    bound.push((module.clone(), vec!["self".to_owned(), module.clone()]));
                }
                at += 2;
            }
            // `#[path = ...]`, also inside a `cfg_attr`, and no `a, path == b`.
            (Token::Word(word), Some(Token::Mark('=')))
                if word == "path"
                    && at > 0
                    && matches!(tokens[at - 1], Token::Mark('[' | ','))
                    && tokens.get(at + 2) != Some(&Token::Mark('=')) =>
            {
                named.push(vec![PATH_ATTRIBUTE.to_owned()]);
                at += 1;
            }
            (Token::Word(word), Some(Token::Colons)) => {
                let mut path = vec![word.clone()];
                at += 1;
                while let (Some(Token::Colons), Some(Token::Word(word))) =
                    (tokens.get(at), tokens.get(at + 1))
                {
                    path.push(word.clone());
                    at += 2;
                }
                named.push(path);
            }
            _ => at += 1,
        }
    }
    (bound, named)
}

/// Returns `path` with `crate`, `self` and `super` replaced by the path of
/// `module`, which names them.
fn absolute(path: &[String], module: &str) -> Words {
    let here: Words = module.split("::").map(str::to_owned).collect();
    let (mut base, mut rest) = match path[0].as_str() {
        "crate" => (here[..1].to_vec(), &path[1..]),
        "self" => (here, &path[1..]),
        "super" => (here, path),
        _ => return path.to_vec(),
    };
    while rest.first().is_some_and(|word| word == "super") {
        base.pop();
        rest = &rest[1..];
    }
    base.extend_from_slice(rest);
    base
}

/// Returns the file of a crate of this workspace that holds what `path`
/// names: the file of the longest module path that `path` starts with.
fn file_of(path: &[String]) -> Option<String> {
    let source = match path[0].as_str() {
        "multiverse" => "crates/multiverse/src",
        "phase" => "crates/phase/src",
        _ => return None,
    };
    let modules = &path[1..];
    (1..=modules.len())
        .rev()
        .map(|length| format!("{source}/{}.rs", modules[..length].join("/")))
        .find(|file| root().join(file).is_file())
        .or_else(|| Some(format!("{source}/lib.rs")))
}

/// Returns each path in `source`, the text of the relay's `file`, that names
/// something outside the inputs, where `crates` are the crates of [`locked`].
fn outside(file: &str, source: &str, crates: &BTreeSet<String>) -> BTreeSet<String> {
    let (_, module) = RELAY.iter().find(|(relay, _)| *relay == file).unwrap();
    let (bound, named) = paths_in(source);
    let through = |names: &BTreeMap<&str, Words>, path: &[String]| {
        names.get(path[0].as_str()).map_or_else(
            || absolute(path, module),
            |start| [start.as_slice(), &path[1..]].concat(),
        )
    };
    // A `use` can start at a module that the file declares, and any other path
    // at a name that a `use` binds.
    let modules: BTreeMap<&str, Words> = bound
        .iter()
        .filter(|(_, path)| path[0] == "self")
        .map(|(name, path)| (name.as_str(), absolute(path, module)))
        .collect();
    let used: Vec<(&str, Words)> = bound
        .iter()
        .map(|(name, path)| (name.as_str(), through(&modules, path)))
        .collect();
    let mut found: BTreeSet<Words> = used.iter().map(|(_, path)| path.clone()).collect();
    let names: BTreeMap<&str, Words> = used.into_iter().collect();
    found.extend(named.iter().map(|path| through(&names, path)));
    found
        .into_iter()
        .filter(|path| !is_input(file, path, crates))
        .map(|path| path.join("::"))
        .collect()
}

/// Reports whether `path`, which the relay's `file` names, lies in the
/// standard library, in a file of [`RELAY`], in one of `crates` or in
/// [`ALLOWED`].
fn is_input(file: &str, path: &[String], crates: &BTreeSet<String>) -> bool {
    let first = path[0].as_str();
    // A type of the file itself, a type parameter or a primitive type.
    let own_type = first.starts_with(char::is_uppercase)
        || matches!(
            first,
            "u8" | "u16" | "u32" | "u64" | "usize" | "i32" | "i64"
        )
        || matches!(first, "char" | "str" | "bool");
    // Clippy's name stands before a lint in an `expect` attribute.
    if own_type || matches!(first, "std" | "core" | "clippy") {
        return true;
    }
    let full = path.join("::");
    let below = |parent: &str| {
        full.strip_prefix(parent)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with("::"))
    };
    if below(REFUSED) {
        return false;
    }
    crates.contains(first)
        || ALLOWED
            .iter()
            .any(|(allowed, parent, _)| *allowed == file && below(parent))
        || file_of(path).is_some_and(|holder| RELAY.iter().any(|(relay, _)| *relay == holder))
}

/// Returns the names under which source names the crates of [`locked`].
fn crates() -> BTreeSet<String> {
    locked(&text_of("Cargo.lock"))
        .iter()
        .filter_map(|package| package.split(' ').next())
        .map(|name| name.replace('-', "_"))
        .collect()
}

#[test]
fn the_relay_code_is_the_digest_of_its_inputs() {
    let right = Inputs::read().digest();
    assert_eq!(
        RELAY_CODE, right,
        "an input of the relay changed, so set RELAY_CODE in crates/multiverse/src/forward/code.rs to {right}"
    );
}

#[test]
fn every_module_and_crate_that_the_relay_names_is_an_input() {
    let crates = crates();
    for (file, _) in RELAY {
        let found = outside(file, &text_of(file), &crates);
        assert!(
            found.is_empty(),
            "{file} names {found:?}, which the relay code does not cover; add the file or the crate to the inputs in crates/multiverse/tests/forward_code.rs"
        );
    }
}

#[test]
fn a_module_or_crate_that_is_no_input_is_found_however_the_relay_names_it() {
    let crates = crates();
    let relay = "crates/multiverse/src/forward/relay.rs";
    for (source, expected) in [
        ("use crate::{clock::pause, ports};", "multiverse::ports"),
        ("use crate::process as p;", "multiverse::process"),
        (
            "fn a() { crate::store::read(1) }",
            "multiverse::store::read",
        ),
        (
            "fn a() { serde_json::from_slice(1) }",
            "serde_json::from_slice",
        ),
        ("use super::install;", "multiverse::forward::install"),
        ("use super::digest_of;", "multiverse::forward::digest_of"),
        (
            "use crate::printable; fn a() { printable::read_json(1) }",
            REFUSED,
        ),
        ("#[path = \"x.rs\"] mod other;", PATH_ATTRIBUTE),
        (
            "#[cfg_attr(unix, path = \"x.rs\")] mod other;",
            PATH_ATTRIBUTE,
        ),
        (
            "/// crate::x\nfn a<'a>(b: &'a str) { c('\"', '\\'', \"\\\"\"); tar::Builder::new() }",
            "tar::Builder::new",
        ),
    ] {
        let found = outside(relay, source, &crates);
        assert_eq!(found, BTreeSet::from([expected.to_owned()]), "{source}");
    }
}

#[test]
fn each_kind_of_input_changes_the_digest() {
    let inputs = Inputs::read();
    let change = |edit: &dyn Fn(&mut Inputs)| {
        let mut changed = inputs.clone();
        edit(&mut changed);
        changed.digest()
    };
    let replace = |text: &mut String, old: &str, new: &str| {
        assert_eq!(text.matches(old).count(), 1, "{old}");
        *text = text.replace(old, new);
    };
    // Changes the value of `key` in the entry of errno alone.
    let relock = |text: &mut String, key: &str| {
        let (before, entry) = text.split_once("name = \"errno\"\n").unwrap();
        let changed = entry.replacen(&format!("{key} = \""), &format!("{key} = \"9"), 1);
        *text = format!("{before}name = \"errno\"\n{changed}");
    };
    let digests = BTreeSet::from([
        inputs.digest(),
        change(&|inputs| inputs.sources[0].1.push('\n')),
        change(&|inputs| relock(&mut inputs.lock, "version")),
        change(&|inputs| relock(&mut inputs.lock, "source")),
        change(&|inputs| relock(&mut inputs.lock, "checksum")),
        change(&|inputs| replace(&mut inputs.toolchain, "channel = \"", "channel = \"9")),
        change(&|inputs| {
            replace(
                &mut inputs.manifest,
                "[profile.release]\n",
                "[profile.release]\nlto = true\n",
            );
        }),
        change(&|inputs| inputs.revision += 1),
    ]);
    assert_eq!(digests.len(), 8, "{digests:?}");
}
