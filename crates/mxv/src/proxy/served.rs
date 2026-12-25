//! What a lifecycle verb prints on standard error after its document.

/// What a lifecycle verb says once its own work is done: the line that names
/// the proxy's URLs, the proxy's warnings, and the last line of a start that
/// left units out. The verb prints it after its document, so the lines follow
/// the unit lines.
#[derive(Debug, Default)]
pub(crate) struct Served {
    /// The lines for standard error.
    pub(super) lines: Vec<String>,
}

impl Served {
    /// Prints the lines on standard error.
    pub(crate) fn print(&self) {
        crate::say(&self.lines);
    }

    /// Adds `line`, which is printed after every line so far.
    pub(crate) fn end_with(&mut self, line: String) {
        self.lines.push(line);
    }

    /// Returns the lines, for a test.
    #[cfg(test)]
    pub(crate) fn lines(&self) -> &[String] {
        &self.lines
    }
}
