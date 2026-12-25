//! What a lost mirror held of a checkout.

use crate::archive::ArchivedCheckout;
use crate::printable::in_quotes;

/// Returns one phrase for each kind of thing that `kept` holds, such as
/// `1 stash`, for a refusal that lists what a lost mirror took with it.
pub(super) fn lost_items(checkout: &ArchivedCheckout) -> Vec<String> {
    let kept = &checkout.kept;
    let plural = |count: usize, one: &str, many: &str| {
        format!("{count} {}", if count == 1 { one } else { many })
    };
    let mut items = Vec::new();
    if !checkout.local_only.is_empty() {
        let of = if checkout.detached {
            "its detached HEAD".to_owned()
        } else {
            in_quotes(&checkout.branch)
        };
        items.push(format!(
            "{} of {of} that origin did not hold when archived",
            plural(checkout.local_only.len(), "commit", "commits")
        ));
    }
    if kept.wip.is_some() {
        items.push("uncommitted work".to_owned());
    }
    if !kept.stashes.is_empty() {
        items.push(plural(kept.stashes.len(), "stash", "stashes"));
    }
    for name in kept.branches.keys() {
        items.push(format!("the local branch {}", in_quotes(name)));
    }
    let tags = kept.tags.keys();
    items.extend(tags.map(|name| format!("the tag {}", in_quotes(name))));
    if !kept.worktree.is_empty() {
        items.push(plural(
            kept.worktree.len(),
            "per-worktree reference",
            "per-worktree references",
        ));
    }
    if !kept.orphans.is_empty() {
        items.push(format!(
            "{} that no branch reaches",
            plural(kept.orphans.len(), "commit", "commits")
        ));
    }
    items
}
