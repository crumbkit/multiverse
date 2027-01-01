//! Folds names for the question whether a file system keeps them apart.

use icu_normalizer::DecomposingNormalizer;

/// Returns `name` in the form that every spelling of it shares: each spelling
/// that differs only in letter case or in its Unicode form.
///
/// Some letters meet only in upper case, such as `\u{df}` and `ss`, or the two
/// small sigmas, so the name goes through lower, upper and lower case. It is
/// decomposed first, because a change of case can move apart two marks whose
/// order does not matter.
pub(crate) fn folded(name: &str) -> String {
    let parts = DecomposingNormalizer::new_nfd().normalize(name);
    parts.to_lowercase().to_uppercase().to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::folded;

    #[test]
    fn every_spelling_of_a_name_folds_to_one_form() {
        for (one, other) in [
            ("refs/heads/Fix", "refs/heads/fix"),
            ("\u{c9}t\u{e9}", "\u{e9}t\u{e9}"),
            ("stra\u{df}e", "strasse"),
            ("STRA\u{1e9e}E", "strasse"),
            ("\u{3b1}\u{3c2}", "\u{3b1}\u{3c3}"),
            ("\u{3b1}\u{3c2}/b", "\u{391}\u{3a3}/b"),
            ("\u{17f}ix", "six"),
            ("\u{b5}", "\u{3bc}"),
            ("caf\u{e9}", "cafe\u{301}"),
            ("CAF\u{c9}", "cafe\u{301}"),
            ("\u{390}", "\u{3b9}\u{308}\u{301}"),
            ("a\u{323}\u{307}", "a\u{307}\u{323}"),
            ("\u{3b1}\u{345}\u{301}", "\u{3b1}\u{301}\u{345}"),
        ] {
            assert_eq!(folded(one), folded(other), "{one} {other}");
        }
    }

    #[test]
    fn two_names_fold_apart() {
        for (one, other) in [
            ("fix", "fix-2"),
            ("cafe", "caf\u{e9}"),
            ("strase", "strasse"),
        ] {
            assert_ne!(folded(one), folded(other), "{one} {other}");
        }
    }
}
