//! Which file the entries of a grant name, and so which units share one entry.

use super::{GrantPlace, GrantScope};

impl GrantScope {
    /// Returns the place that an entry of this scope's grants names for an app
    /// that `from` declares: `from` in a scope with checkouts, and `None` in
    /// one without, whose grants name no file. Two apps of one name share an
    /// approval exactly when this place is the same for both.
    #[must_use]
    pub fn entry_place(&self, from: Option<GrantPlace>) -> Option<GrantPlace> {
        from.filter(|_| !self.checkouts().is_empty())
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::{GrantPlace, GrantScope};

    #[test]
    fn an_entry_names_its_file_only_in_a_scope_with_checkouts() {
        let source = PathBuf::from("/nowhere/shop");
        let one = GrantScope::new("shop", [source.clone()]);
        let several = one
            .clone()
            .with_checkouts([(source.clone(), "shop-".to_owned())]);
        for place in [GrantPlace::Workspace, GrantPlace::Checkout(source)] {
            assert_eq!(one.entry_place(Some(place.clone())), None);
            assert_eq!(several.entry_place(Some(place.clone())), Some(place));
        }
        assert_eq!(several.entry_place(None), None);
    }
}
