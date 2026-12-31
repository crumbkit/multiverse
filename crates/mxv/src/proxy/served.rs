//! What a lifecycle verb prints on standard error after its document.

/// What a lifecycle verb says once its own work is done: the line that names
/// the proxy's URLs, the proxy's warnings, and the last line of a start that
/// left units out. The verb prints it after its document, so the lines follow
/// the unit lines.
#[derive(Debug, Default)]
pub(crate) struct Served {
    /// Each URL that the proxy serves, as `web at https://name`.
    pub(super) urls: Vec<String>,
    /// The lines for standard error that follow the URLs.
    pub(super) lines: Vec<String>,
}

impl Served {
    /// Prints the lines on standard error.
    pub(crate) fn print(&self) {
        if !self.urls.is_empty() {
            crate::say(&[format!("mxv serves {}.", super::join(&self.urls))]);
        }
        crate::say(&self.lines);
    }

    /// Leaves out each URL of `shown`, which the document already prints.
    pub(crate) fn leave_out(&mut self, shown: &[String]) {
        self.urls.retain(|url| !shown.contains(url));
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
