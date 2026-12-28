//! A workspace's name as a bare word of `mxv status` or `mxv archive`, which
//! take it only as the value of `--workspace`.

use crumbkit::Call;
use multiverse::Store;

use super::{Line, Places};
use crate::verbs::parse_name;

/// The options beside which no step is offered: the caller named a workspace
/// already, or the command would lose work or data, which mxv leaves to a
/// person.
const NO_STEP: [&str; 3] = ["workspace", "force", "delete_volumes"];

/// Returns the caller's command with `--workspace` before its one bare word,
/// or `None` when no record has that name.
pub(super) fn bare(line: &Line<'_>, places: &Places) -> Option<Call> {
    let [at] = line.bare[..] else {
        return None;
    };
    if NO_STEP.iter().any(|option| line.has(option)) {
        return None;
    }
    let name = parse_name(line.words.get(at)?).ok()?;
    Store::new(places.records.clone()).read(&name).ok()??;
    let mut words: Vec<String> = line.words.iter().map(|word| (*word).to_owned()).collect();
    words.insert(at, "--workspace".to_owned());
    Some(Call::typed(words))
}
