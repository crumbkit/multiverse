use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex, mpsc};
use std::time::Duration;

use super::together;

/// Counts the reads that are open at the same time.
#[derive(Default)]
pub(crate) struct Open {
    /// How many reads have begun, how many are open, and the most that were
    /// open at once.
    counts: Mutex<(usize, usize, usize)>,
    /// Tells the waiting reads that another one has begun.
    begun: Condvar,
}

impl Open {
    /// Opens a read, waits until `wanted` reads have begun, and closes it. It
    /// fails the test when they have not begun after 5 seconds.
    pub(crate) fn wait_for(&self, wanted: usize) {
        let mut counts = self.counts.lock().unwrap();
        counts.0 += 1;
        counts.1 += 1;
        counts.2 = counts.2.max(counts.1);
        self.begun.notify_all();
        let (mut counts, waited) = self
            .begun
            .wait_timeout_while(counts, Duration::from_secs(5), |counts| counts.0 < wanted)
            .unwrap();
        counts.1 -= 1;
        let begun = counts.0;
        drop(counts);
        assert!(!waited.timed_out(), "only {begun} of {wanted} reads began");
    }

    /// Returns the most reads that were open at once.
    pub(crate) fn most(&self) -> usize {
        self.counts.lock().unwrap().2
    }
}

#[test]
fn as_many_reads_as_the_limit_run_at_once_and_no_more() {
    let open = Open::default();
    let results = together((0..20).collect(), 4, |item: usize| {
        open.wait_for(4);
        item * 10
    });
    assert_eq!(results, (0..20).map(|item| item * 10).collect::<Vec<_>>());
    assert_eq!(open.most(), 4);
}

#[test]
fn a_result_keeps_the_place_of_its_item_when_a_later_read_ends_first() {
    let (ended, wait) = mpsc::channel();
    let wait = Mutex::new(wait);
    let results = together(vec!["first", "second"], 2, |item| {
        if item == "first" {
            let wait = wait.lock().unwrap();
            wait.recv_timeout(Duration::from_secs(5)).unwrap();
        } else {
            ended.send(()).unwrap();
        }
        item
    });
    assert_eq!(results, ["first", "second"]);
}

#[test]
fn no_item_and_a_limit_of_none_still_give_every_result() {
    assert_eq!(together(Vec::<u8>::new(), 4, |item| item), [0_u8; 0]);
    assert_eq!(together(vec![1, 2, 3], 0, |item| item), [1, 2, 3]);
}

#[test]
fn a_read_that_panics_gives_no_list_at_all() {
    for panics in 0..4 {
        let ran = AtomicUsize::new(0);
        let result = catch_unwind(AssertUnwindSafe(|| {
            together((0..4).collect(), 2, |item: usize| {
                ran.fetch_add(1, Ordering::SeqCst);
                assert_ne!(item, panics, "the read of this item panics");
                item
            })
        }));
        assert!(result.is_err(), "the panic of item {panics} was lost");
        assert!(ran.load(Ordering::SeqCst) > panics);
    }
}
