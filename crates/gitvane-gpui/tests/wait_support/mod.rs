use std::future::poll_fn;
use std::task::Poll;

use gpui::{BackgroundExecutor, ForegroundExecutor};

pub fn block_until(
    background: &BackgroundExecutor,
    foreground: &ForegroundExecutor,
    mut ready: impl FnMut() -> bool,
) {
    background.allow_parking();
    foreground.block_test(poll_fn(|_| if ready() { Poll::Ready(()) } else { Poll::Pending }));
}
