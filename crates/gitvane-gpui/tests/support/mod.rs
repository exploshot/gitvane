use std::future::poll_fn;
use std::task::Poll;

use gpui::{BackgroundExecutor, Bounds, ForegroundExecutor, Pixels, VisualTestContext};

pub fn draw(cx: &mut VisualTestContext) {
    cx.update(|window, cx| window.draw(cx).clear(cx));
}

pub fn redraw(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    draw(cx);
}

pub fn block_until(
    background: &BackgroundExecutor,
    foreground: &ForegroundExecutor,
    mut ready: impl FnMut() -> bool,
) {
    background.allow_parking();
    foreground.block_test(poll_fn(|_| if ready() { Poll::Ready(()) } else { Poll::Pending }));
}

pub fn settle(cx: &mut VisualTestContext, mut ready: impl FnMut(&mut VisualTestContext) -> bool) {
    let background = cx.executor();
    let foreground = cx.foreground_executor().clone();
    block_until(&background, &foreground, || {
        draw(cx);
        ready(cx)
    });
}

pub fn bounds(cx: &mut VisualTestContext, selector: String) -> Option<Bounds<Pixels>> {
    let leaked: &'static str = Box::leak(selector.into_boxed_str());
    cx.debug_bounds(leaked)
}
