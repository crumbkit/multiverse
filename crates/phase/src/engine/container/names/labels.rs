//! The labels of a docker object, in the order that phase writes them.

#[cfg(test)]
mod tests;

/// The labels that phase gives a docker object, each a key and a value.
/// They keep the order in which they were added, because `mxv add` prints
/// a command that holds the labels of a volume.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Labels(Vec<(String, String)>);

impl Labels {
    /// Adds the label `key` with the value `value` after the others.
    pub(crate) fn add(&mut self, key: String, value: &str) {
        self.0.push((key, value.to_owned()));
    }

    /// Returns each key with its value.
    pub(crate) fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.0
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_str()))
    }

    /// Returns each label as `<key>=<value>`, the form that `docker` takes
    /// after `--label`.
    pub(crate) fn pairs(&self) -> impl Iterator<Item = String> {
        self.iter().map(|(key, value)| format!("{key}={value}"))
    }

    /// Returns the arguments that give a docker object the labels:
    /// `--label` before each pair.
    pub(crate) fn arguments(&self) -> Vec<String> {
        self.pairs()
            .flat_map(|pair| ["--label".to_owned(), pair])
            .collect()
    }
}
