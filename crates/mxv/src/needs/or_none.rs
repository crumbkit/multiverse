//! The text cell of a value of `mxv needs` that is empty.

use std::fmt;

use crumbkit::Shown;
use crumbkit::serde::{Serialize, Serializer};
use crumbkit::shown;

/// A value that holds nothing. It reads `none` in text and keeps the
/// value's own form, such as `[]` or `null`, in JSON.
struct Nothing<'a, T>(&'a T);

impl<T> fmt::Display for Nothing<'_, T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("none")
    }
}

impl<T: Serialize> Shown for Nothing<'_, T> {
    fn json<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

/// Serializes `value`, a list or an option, as it is, except that an empty
/// one reads `none` in a text cell. crumbkit's table leaves out a column
/// whose cells are all empty, and the text would then not say that a
/// checkout needs nothing or that nothing meets a need.
///
/// # Errors
///
/// Returns the serializer's error.
pub(super) fn or_none<T, S>(value: &T, serializer: S) -> Result<S::Ok, S::Error>
where
    T: Serialize,
    for<'a> &'a T: IntoIterator,
    S: Serializer,
{
    if value.into_iter().next().is_none() {
        shown::serialize(&Nothing(value), serializer)
    } else {
        value.serialize(serializer)
    }
}
