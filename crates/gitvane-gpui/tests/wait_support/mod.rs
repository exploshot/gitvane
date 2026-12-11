use std::future::poll_fn;
use std::task::Poll;

use gpui::{BackgroundExecutor, ForegroundExecutor};

const MAX_POLLS: usize = 10_000;

#[track_caller]
pub fn block_until(
    background: &BackgroundExecutor,
    foreground: &ForegroundExecutor,
    description: &'static str,
    mut ready: impl FnMut() -> bool,
) {
    background.allow_parking();
    let caller = std::panic::Location::caller();
    let mut polls = 0;
    foreground.block_test(poll_fn(|_| {
        if ready() {
            return Poll::Ready(());
        }
        polls += 1;
        assert!(
            polls < MAX_POLLS,
            "gave up after {MAX_POLLS} polls waiting for {description} at {caller}"
        );
        Poll::Pending
    }));
}
