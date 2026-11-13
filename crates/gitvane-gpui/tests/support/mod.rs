use std::future::poll_fn;
use std::task::Poll;

use gpui::{BackgroundExecutor, Bounds, Pixels, VisualTestContext};

pub fn draw(cx: &mut VisualTestContext) {
    cx.update(|window, cx| window.draw(cx).clear(cx));
}

pub fn redraw(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    draw(cx);
}

pub fn block_until(executor: &BackgroundExecutor, mut ready: impl FnMut() -> bool) {
    executor.allow_parking();
    executor.block_test(poll_fn(|_| if ready() { Poll::Ready(()) } else { Poll::Pending }));
}

pub fn settle(cx: &mut VisualTestContext, mut ready: impl FnMut(&mut VisualTestContext) -> bool) {
    let executor = cx.executor();
    block_until(&executor, || {
        draw(cx);
        ready(cx)
    });
}

pub fn bounds(cx: &mut VisualTestContext, selector: String) -> Option<Bounds<Pixels>> {
    let leaked: &'static str = Box::leak(selector.into_boxed_str());
    cx.debug_bounds(leaked)
}
