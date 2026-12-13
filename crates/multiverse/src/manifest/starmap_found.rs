//! What mxv found at the path of a process's starmap file.

/// What mxv found at the path of a process's starmap file that is not a
/// regular file inside the checkout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum StarmapFound {
    /// No file is at the path.
    Missing,
    /// The path is a symbolic link, or reaches outside the checkout
    /// through a linked directory.
    Link,
    /// The path is a directory or another kind of file that is not a
    /// regular file.
    NotAFile,
    /// The path's file type cannot be read.
    Unreadable,
}

impl StarmapFound {
    /// Returns the value's name in an error's fields, such as `missing`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Missing => "missing",
            Self::Link => "link",
            Self::NotAFile => "not_a_file",
            Self::Unreadable => "unreadable",
        }
    }
}
