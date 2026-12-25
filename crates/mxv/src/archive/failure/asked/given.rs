//! The flags that the caller gave, and the call that repeats them.

use crumbkit::{Call, Then, Yes};

use crate::archive::{ArchiveArgs, RestoreArgs};
use crate::cli::RemoveArgs;

/// The flags that the caller gave.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each field is one flag of the command line"
)]
pub(crate) struct Given {
    /// `--force`.
    pub(in crate::archive::failure) force: bool,
    /// `--from-origin`.
    pub(in crate::archive::failure) from_origin: bool,
    /// `--delete-volumes`.
    pub(in crate::archive::failure) delete_volumes: bool,
    /// `--yes`.
    pub(in crate::archive::failure) yes: bool,
    /// `--dry-run`.
    pub(in crate::archive::failure) dry_run: bool,
}

impl Given {
    /// Returns every flag, with `--dry-run` when `dry_run`.
    #[cfg(test)]
    pub(crate) const fn all(dry_run: bool) -> Self {
        Self::of_bits(if dry_run { 31 } else { 15 })
    }

    /// Returns `mxv` with `words` and these flags.
    #[cfg(test)]
    pub(crate) fn call_for_test(self, words: &[&str]) -> Call {
        self.call(words)
    }

    /// Returns these flags without those that `verb` does not take: `archive`,
    /// `restore` or `remove`.
    #[cfg(test)]
    pub(crate) fn for_verb(self, verb: &str) -> Self {
        Self {
            force: self.force && verb != "remove",
            from_origin: self.from_origin && verb == "restore",
            delete_volumes: self.delete_volumes && verb != "restore",
            ..self
        }
    }

    /// Returns the flags whose bits are set in `bits`, `--dry-run` the last
    /// of the five.
    #[cfg(test)]
    pub(crate) const fn of_bits(bits: u8) -> Self {
        Self {
            force: bits & 1 != 0,
            from_origin: bits & 2 != 0,
            delete_volumes: bits & 4 != 0,
            yes: bits & 8 != 0,
            dry_run: bits & 16 != 0,
        }
    }

    /// Returns the flags of `args`, in a run that is a dry run when
    /// `dry_run`. A caller of `mxv sweep` or `mxv clean` gave none of the
    /// flags with which those archive a workspace.
    pub(crate) fn archive(args: &ArchiveArgs, dry_run: bool) -> Self {
        if args.unattended {
            return Self::default();
        }
        Self {
            force: args.force,
            from_origin: false,
            delete_volumes: args.delete_volumes,
            yes: args.yes != Yes::default(),
            dry_run,
        }
    }

    /// Returns the flags of `args`, in a run that is a dry run when
    /// `dry_run`.
    pub(crate) fn restore(args: &RestoreArgs, dry_run: bool) -> Self {
        Self {
            force: args.force,
            from_origin: args.from_origin,
            delete_volumes: false,
            yes: args.yes != Yes::default(),
            dry_run,
        }
    }

    /// Returns the flags of `args`, a removal of an archive, in a run that
    /// is a dry run when `dry_run`.
    pub(crate) fn remove(args: &RemoveArgs, dry_run: bool) -> Self {
        Self {
            force: false,
            from_origin: false,
            delete_volumes: args.delete_volumes,
            yes: args.yes != Yes::default(),
            dry_run,
        }
    }

    /// Reports whether the refused command itself can lose work: it leaves
    /// out what an archive or a restore cannot keep, or deletes docker
    /// volumes. A dry run loses nothing.
    pub(crate) const fn loses(self) -> bool {
        (self.force || self.from_origin || self.delete_volumes) && !self.dry_run
    }

    /// Returns these flags for a dry run, which asks nothing.
    pub(in crate::archive::failure) const fn checking(self) -> Self {
        Self {
            yes: false,
            dry_run: true,
            ..self
        }
    }

    /// Returns `mxv` with `words` and these flags, for a step that can lose
    /// work. A person runs it in a terminal and answers its question, because
    /// the caller's `--yes` answered another one. After a dry run it is a dry
    /// run too, which loses nothing.
    pub(in crate::archive::failure) fn lossy(self, words: &[&str]) -> Then {
        let call = Self { yes: false, ..self }.call(words);
        if self.dry_run {
            Then::Run(call)
        } else {
            Then::Terminal(call)
        }
    }

    /// Returns `words` with these flags after them, without `--yes`.
    pub(crate) fn words(self, words: &[&str]) -> Vec<String> {
        Self { yes: false, ..self }.typed(words)
    }

    /// Returns `mxv` with `words` and these flags.
    pub(in crate::archive::failure) fn call(self, words: &[&str]) -> Call {
        Call::typed(self.typed(words))
    }

    /// Returns `words` with these flags after them.
    fn typed(self, words: &[&str]) -> Vec<String> {
        let flags = [
            (self.force, "--force"),
            (self.from_origin, "--from-origin"),
            (self.delete_volumes, "--delete-volumes"),
            (self.yes, "--yes"),
            (self.dry_run, "--dry-run"),
        ];
        let flags = flags.iter().filter(|(given, _)| *given);
        let words = words.iter().chain(flags.map(|(_, flag)| flag));
        words.map(|word| (*word).to_owned()).collect()
    }
}
