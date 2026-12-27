//! The units and tasks of a set of repositories that waits, as the lines and the
//! details of a question name them.

use multiverse::phase::GrantPlace;
use multiverse::{AskedUnit, Consumer, PermissionAsk};

use super::Waits;
use crate::grants::entries::Entries;

/// One grant entry that a yes writes, as the last lines of a question name it.
#[derive(Debug)]
pub(in crate::grants) struct Entry {
    /// The unit or the task.
    pub(in crate::grants) consumer: Consumer,
    /// The file that the entry names.
    pub(in crate::grants) from: Option<GrantPlace>,
    /// Whether a unit that it covers runs outside the sandbox, as every task
    /// does.
    pub(in crate::grants) outside: bool,
    /// Whether the yes itself lets it leave the sandbox.
    pub(in crate::grants) leaves: bool,
}

impl Waits {
    /// Returns one short line for each thing that a yes grants, as the question
    /// prints them.
    pub(crate) fn lines(&self) -> Vec<String> {
        let entries = Entries::of(std::slice::from_ref(self));
        entries.lines.into_iter().flatten().collect()
    }

    /// Returns each unit that asks for a permission, in name order.
    pub(in crate::grants) fn asked_units(&self) -> Vec<AskedUnit> {
        let asked = self.permissions.iter().flat_map(PermissionAsk::units);
        asked.collect()
    }

    /// Returns the names of the secrets that a yes lets `unit` receive and that
    /// no line of a secret names, because mxv may read them already or keeps them
    /// itself.
    pub(in crate::grants) fn received(&self, unit: &AskedUnit) -> Vec<String> {
        let named = |name: &&String| {
            self.secrets().any(|asked| {
                asked.consumer.is_unit(&unit.unit)
                    && asked.from == unit.from
                    && asked.variable == **name
            })
        };
        let names = unit.receives.iter();
        names.filter(|name| !named(name)).cloned().collect()
    }

    /// Returns the entries of [`Waits::units`]: the units outside the sandbox,
    /// then the tasks, then the other units.
    pub(in crate::grants) fn outside_first(&self) -> Vec<Entry> {
        let mut entries = self.units();
        entries.sort_by_key(|entry| match (entry.consumer.task(), entry.outside) {
            (Some(_), _) => 1,
            (None, true) => 0,
            (None, false) => 2,
        });
        entries
    }

    /// Returns each entry that a yes writes a permission or a secret for, the
    /// permissions first.
    pub(in crate::grants) fn units(&self) -> Vec<Entry> {
        let mut entries: Vec<Entry> = Vec::new();
        for asked in self.asked_units() {
            entries.push(self.entry(Consumer::Unit(asked.unit), asked.from));
        }
        for asked in self.secrets() {
            let mut listed = entries.iter();
            if !listed.any(|entry| entry.consumer == asked.consumer && entry.from == asked.from) {
                entries.push(self.entry(asked.consumer.clone(), asked.from.clone()));
            }
        }
        entries
    }

    /// Returns the entry of `consumer` and `from`.
    fn entry(&self, consumer: Consumer, from: Option<GrantPlace>) -> Entry {
        let unit = consumer.unit();
        Entry {
            outside: unit.is_none_or(|unit| self.runs_outside(unit, from.as_ref())),
            leaves: unit.is_some_and(|unit| self.leaves(unit, from.as_ref())),
            consumer,
            from,
        }
    }
}
