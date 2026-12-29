//! Contacts the different origins of one creation at the same time.
//!
//! The work on one mirror stays in one thread and in the order given, and
//! each fetch still takes its mirror's lock, one lock at a time in each
//! thread, so no thread waits for a lock while it holds another. The result
//! is the one that the same work gives one after another: when several
//! repositories fail, the first one given is reported.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::{panic, thread};

use super::Workspaces;
use super::repo::{Found, Placed};
use super::start::{Fetch, default_branch};
use crate::backend::Backend;
use crate::error::Error;
use crate::mirror::Origin;
use crate::record::Checkout;

/// How many origins one creation contacts at the same time.
const MOST_AT_ONCE: usize = 4;

/// Runs `work` with each number of `groups`, which hold the numbers below
/// `count`, each at most once and in ascending order, and returns the result
/// for each number below `count`. The numbers of one group run one after
/// another, and up to [`MOST_AT_ONCE`] groups run at the same time, one of
/// them in this thread.
///
/// Once `failed` holds for the result of a number, no higher number starts,
/// and its result is `None`, as is that of a number in no group. Every lower
/// number still runs, so the first failure in the results is the one that a
/// run of one number after another would have stopped at.
pub(super) fn together<R: Send>(
    count: usize,
    groups: &[Vec<usize>],
    work: impl Fn(usize) -> R + Sync,
    failed: impl Fn(&R) -> bool + Sync,
) -> Vec<Option<R>> {
    let next = AtomicUsize::new(0);
    let lowest_failure = AtomicUsize::new(usize::MAX);
    let worker = || {
        let mut done = Vec::new();
        while let Some(group) = groups.get(next.fetch_add(1, Ordering::SeqCst)) {
            for &index in group {
                if lowest_failure.load(Ordering::SeqCst) < index {
                    break;
                }
                let result = work(index);
                if failed(&result) {
                    lowest_failure.fetch_min(index, Ordering::SeqCst);
                }
                done.push((index, result));
            }
        }
        done
    };
    let done = thread::scope(|scope| {
        // This thread takes the groups of each helper that the machine
        // refuses to start.
        let helpers: Vec<_> = (1..groups.len().min(MOST_AT_ONCE))
            .filter_map(|_| thread::Builder::new().spawn_scoped(scope, &worker).ok())
            .collect();
        let mut done = worker();
        for helper in helpers {
            match helper.join() {
                Ok(more) => done.extend(more),
                Err(panicked) => panic::resume_unwind(panicked),
            }
        }
        done
    });
    let mut results: Vec<Option<R>> = Vec::new();
    results.resize_with(count, || None);
    for (index, result) in done {
        if let Some(place) = results.get_mut(index) {
            *place = Some(result);
        }
    }
    results
}

/// Returns the places of `mirrors` in groups of the same mirror, in the order
/// of each group's first place. A place without a mirror is a group of its
/// own. Two paths that differ only in letter case count as one mirror,
/// because they are one directory on a file system that ignores case.
fn grouped(mirrors: impl Iterator<Item = Option<PathBuf>>) -> Vec<Vec<usize>> {
    let mut groups: Vec<(Option<String>, Vec<usize>)> = Vec::new();
    for (index, mirror) in mirrors.enumerate() {
        let key = mirror.map(|mirror| mirror.to_string_lossy().to_lowercase());
        let same = groups
            .iter_mut()
            .find(|(other, _)| key.is_some() && *other == key);
        match same {
            Some((_, group)) => group.push(index),
            None => groups.push((key, vec![index])),
        }
    }
    groups.into_iter().map(|(_, group)| group).collect()
}

impl<B: Backend> Workspaces<B> {
    /// Returns the places of `placed` in groups of the same mirror below
    /// `mirrors`, for [`together`]. A repository whose origin cannot be read
    /// is a group of its own, because its plan contacts no origin and fails.
    pub(super) fn by_mirror(&self, placed: &[Placed], mirrors: &Path) -> Vec<Vec<usize>> {
        if placed.len() < 2 {
            return vec![(0..placed.len()).collect()];
        }
        grouped(placed.iter().map(|one| match &one.found {
            Found::Repository(repository) => {
                let url = self.backend.origin_url(&repository.root).ok()?;
                let origin = Origin::of(url, &repository.root)?;
                Some(mirrors.join(origin.key))
            }
            Found::Origin { mirror, .. } => Some(mirror.clone()),
        }))
    }

    /// Fetches the mirrors of `checkouts` that the plan did not fetch, as
    /// `fetches` says, and returns for each checkout how the fetch of its
    /// mirror ended, or `None` for a checkout whose mirror this did not
    /// fetch.
    ///
    /// It leaves a mirror that several checkouts share to the clones. Each
    /// of them fetches the mirror right before it clones it, because a fetch
    /// points the mirror's `HEAD` at the default branch of its own checkout.
    /// It fetches nothing when only one mirror is left, which the clone
    /// fetches as well.
    pub(super) fn fetch_together(
        &self,
        checkouts: &[Checkout],
        fetches: &[Fetch],
    ) -> Vec<Option<Result<(), Error>>> {
        let mirrors = checkouts
            .iter()
            .map(|checkout| checkout.mirror().map(Path::to_path_buf));
        let mut groups = grouped(mirrors);
        groups.retain(|group| match group.as_slice() {
            [index] => fetches.get(*index).is_some_and(|fetch| !fetch.done),
            _ => false,
        });
        if groups.len() < 2 {
            groups.clear();
        }
        together(
            checkouts.len(),
            &groups,
            |index| match (checkouts.get(index), fetches.get(index)) {
                (Some(checkout), Some(fetch)) => self.fetch_mirror_of(checkout, fetch),
                _ => Ok(()),
            },
            Result::is_err,
        )
    }

    /// Makes the mirror of `checkout` when it does not exist and fetches it
    /// from the address of `fetch`, under the mirror's lock. It leaves a
    /// checkout without a mirror as it is, as the clone does.
    fn fetch_mirror_of(&self, checkout: &Checkout, fetch: &Fetch) -> Result<(), Error> {
        let Some(mirror) = checkout.mirror() else {
            return Ok(());
        };
        let _lock = self.lock_mirror(mirror)?;
        self.backend.prepare_mirror(mirror)?;
        let default = default_branch(&checkout.base);
        self.backend.fetch_mirror(mirror, &fetch.address, &default)
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::{grouped, together};

    #[test]
    fn every_result_has_the_place_of_its_number() {
        let groups = [vec![0, 3], vec![1], vec![2], vec![4], vec![5], vec![6]];
        let results = together(8, &groups, |index| index * 10, |_| false);
        let expected: Vec<Option<usize>> = (0..7).map(|index| Some(index * 10)).collect();
        assert_eq!(results[..7], expected);
        assert_eq!(results[7], None);
    }

    #[test]
    fn a_failure_stops_the_higher_numbers_of_its_group_and_no_lower_number() {
        // The one group runs in this thread, so the order is fixed.
        let ran = AtomicUsize::new(0);
        let work = |index: usize| {
            ran.fetch_add(1, Ordering::SeqCst);
            index != 1
        };
        let results = together(3, &[vec![0, 1, 2]], work, |succeeded| !succeeded);
        assert_eq!(results, [Some(true), Some(false), None]);
        assert_eq!(ran.load(Ordering::SeqCst), 2);
        // Every number below the lowest failure has a result, in whatever
        // order the groups end.
        let groups: Vec<Vec<usize>> = (0..9).map(|index| vec![index]).collect();
        let results = together(9, &groups, |index| index < 6, |succeeded| !succeeded);
        assert_eq!(
            results[..7],
            [
                Some(true),
                Some(true),
                Some(true),
                Some(true),
                Some(true),
                Some(true),
                Some(false)
            ]
        );
    }

    #[test]
    fn the_places_of_one_mirror_are_one_group() {
        let mirrors = [
            Some("/m/github.com/acme/api.git"),
            None,
            Some("/m/github.com/acme/web.git"),
            Some("/m/github.com/Acme/API.git"),
            None,
        ];
        let groups = grouped(mirrors.into_iter().map(|path| path.map(PathBuf::from)));
        assert_eq!(groups, [vec![0, 3], vec![1], vec![2], vec![4]]);
    }
}
