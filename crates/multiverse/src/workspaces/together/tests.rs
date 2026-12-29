use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::Duration;

use super::{grouped, together};

/// The numbers whose work has begun.
#[derive(Default)]
struct Begun(Mutex<BTreeSet<usize>>, Condvar);

impl Begun {
    /// Notes that the work of `index` has begun.
    fn note(&self, index: usize) {
        self.0.lock().unwrap().insert(index);
        self.1.notify_all();
    }

    /// Waits until the work of each of `wanted` has begun, and fails the test
    /// when it has not after 5 seconds.
    fn wait_for(&self, wanted: &[usize]) {
        let begun = self.0.lock().unwrap();
        let (begun, waited) = self
            .1
            .wait_timeout_while(begun, Duration::from_secs(5), |begun| {
                !wanted.iter().all(|index| begun.contains(index))
            })
            .unwrap();
        assert!(!waited.timed_out(), "only {begun:?} began");
    }
}

#[test]
fn every_result_has_the_place_of_its_number() {
    let groups = [vec![0, 3], vec![1], vec![2], vec![4], vec![5], vec![6]];
    let results = together(8, &groups, |index| index * 10, |_| false);
    let expected: Vec<Option<usize>> = (0..7).map(|index| Some(index * 10)).collect();
    assert_eq!(results[..7], expected);
    assert_eq!(results[7], None);
}

#[test]
fn a_failure_stops_the_higher_numbers_of_its_group() {
    // The one group runs in this thread, so the order is fixed.
    let ran = AtomicUsize::new(0);
    let work = |index: usize| {
        ran.fetch_add(1, Ordering::SeqCst);
        index != 1
    };
    let results = together(3, &[vec![0, 1, 2]], work, |succeeded| !succeeded);
    assert_eq!(results, [Some(true), Some(false), None]);
    assert_eq!(ran.load(Ordering::SeqCst), 2);
}

#[test]
fn four_groups_run_at_once_and_a_lower_number_starts_after_a_higher_one_failed() {
    let begun = Begun::default();
    // The first four groups hold the four threads until all of them have
    // begun. Then 4 fails, and the others wait for 1, which only the thread of
    // 4 can start. So 1 starts after a higher number failed, and 0 fails after
    // 4 did.
    let groups = [vec![0], vec![2], vec![3], vec![4], vec![1]];
    let work = |index: usize| {
        begun.note(index);
        begun.wait_for(&[0, 2, 3, 4]);
        if index != 4 {
            begun.wait_for(&[1]);
        }
        !matches!(index, 0 | 4)
    };
    let results = together(5, &groups, work, |succeeded| !succeeded);
    assert_eq!(
        results,
        [Some(false), Some(true), Some(true), Some(true), Some(false)]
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
