//! The time a page's parsing may take.
//!
//! The original parses a site's pages with AngleSharp and gives up on an
//! indexer request after its timeout: a test or a search ends with an
//! error, whatever the site served. The engine's CPU-bound steps (the
//! page's tree, the selectors, the filters, the templates) run here under
//! a deadline that the loops whose length the page decides check as they
//! go: past it they stop, and the step fails with [`EXPIRED`]. The caller
//! waits no longer than the deadline in any case (see
//! `Service::bounded`).

use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

/// What a step past its deadline fails with: .NET's message for a
/// request that timed out.
pub const EXPIRED: &str = "The operation has timed out.";

/// What a step fails with when the site's answer is past the limits on
/// what is read of one.
pub const TOO_LARGE: &str = "The answer is too large to be read.";

thread_local! {
    static DEADLINE: Cell<Option<Instant>> = const { Cell::new(None) };
    /// Calls since the clock was last read: it is read every so often,
    /// not on each step of a loop.
    static TICKS: Cell<u32> = const { Cell::new(0) };
    static PASSED: Cell<bool> = const { Cell::new(false) };
    static REFUSED: Cell<bool> = const { Cell::new(false) };
}

/// The steps running under a deadline, on every thread.
static RUNNING: AtomicUsize = AtomicUsize::new(0);

/// How many steps are running under a deadline: none once every request
/// has ended, its own steps included.
pub fn running() -> usize {
    RUNNING.load(Ordering::SeqCst)
}

/// Run `f` on this thread under `deadline`; the earlier deadline of the
/// thread, if any, is back after.
pub fn within<T>(deadline: Instant, f: impl FnOnce() -> T) -> T {
    RUNNING.fetch_add(1, Ordering::SeqCst);
    let before = DEADLINE.with(|d| d.replace(Some(deadline)));
    let passed = PASSED.with(|p| p.replace(false));
    let refused = REFUSED.with(|r| r.replace(false));
    struct Restore(Option<Instant>, bool, bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            DEADLINE.with(|d| d.set(self.0));
            PASSED.with(|p| p.set(self.1));
            REFUSED.with(|r| r.set(self.2));
            RUNNING.fetch_sub(1, Ordering::SeqCst);
        }
    }
    let _restore = Restore(before, passed, refused);
    f()
}

/// End the step running on this thread because the page is past the
/// limits: its loops stop as past the deadline, and its caller answers
/// [`TOO_LARGE`]. Nothing outside a step.
pub fn refuse() {
    if DEADLINE.with(Cell::get).is_some() {
        PASSED.with(|p| p.set(true));
        REFUSED.with(|r| r.set(true));
    }
}

/// Whether the step running on this thread was ended by [`refuse`].
pub fn refused() -> bool {
    REFUSED.with(Cell::get)
}

/// Whether the deadline of the step running on this thread has passed;
/// false outside any. Cheap enough for the inner loops: the clock is read
/// once every 256 calls, and once passed it stays passed.
pub fn expired() -> bool {
    if PASSED.with(Cell::get) {
        return true;
    }
    let Some(deadline) = DEADLINE.with(Cell::get) else {
        return false;
    };
    let ticks = TICKS.with(|t| {
        let n = t.get().wrapping_add(1);
        t.set(n);
        n
    });
    if !ticks.is_multiple_of(256) {
        return false;
    }
    let passed = Instant::now() >= deadline;
    if passed {
        PASSED.with(|p| p.set(true));
    }
    passed
}

/// Whether the deadline has passed, the clock read now: what a step's
/// caller asks once the step is over.
pub fn passed() -> bool {
    PASSED.with(Cell::get) || DEADLINE.with(Cell::get).is_some_and(|d| Instant::now() >= d)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn a_deadline_passes_and_is_restored() {
        assert!(!expired());
        let past = Instant::now() - Duration::from_millis(1);
        within(past, || {
            assert!((0..300).any(|_| expired()));
            assert!(expired(), "once passed it stays passed");
            let later = Instant::now() + Duration::from_secs(60);
            within(later, || assert!(!(0..1000).any(|_| expired())));
            assert!(expired(), "the outer deadline is back");
        });
        assert!(!expired());
    }
}
