use gitvane_gpui::clipboard::{CopyNotice, copy_to_clipboard};
use gitvane_gpui::element_ids::COPY_NOTICE_SELECTOR;
use gitvane_gpui::messages::MessageCentre;
use gitvane_gpui::{copy, theme};
use gpui::{TestAppContext, VisualTestContext};

const FIRST_VALUE: &str = "ABCD-1234";
const SECOND_VALUE: &str = "https://example.invalid/pull/1";

fn shown_line(cx: &mut VisualTestContext) -> Option<&'static str> {
    crate::support::redraw(cx);
    let drawn = crate::support::bounds(cx, COPY_NOTICE_SELECTOR.to_owned()).is_some();
    let line = cx.update(|_, cx| cx.try_global::<CopyNotice>().map(|notice| notice.line));
    assert_eq!(drawn, line.is_some());
    line
}

#[gpui::test]
fn a_copy_confirms_itself_briefly_and_leaves_no_message(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let (messages, cx) = cx.add_window_view(|_, _| MessageCentre::new());
    let half = theme::COPY_NOTICE_DURATION / 2;

    cx.update(|_, cx| copy_to_clipboard(FIRST_VALUE, copy::COPIED_CODE.as_str(), cx));
    assert_eq!(shown_line(cx), Some(copy::COPIED_CODE.as_str()));

    cx.executor().advance_clock(half);
    cx.update(|_, cx| copy_to_clipboard(SECOND_VALUE, copy::COPIED_LINK.as_str(), cx));
    cx.executor().advance_clock(half);
    assert_eq!(shown_line(cx), Some(copy::COPIED_LINK.as_str()));
    let copied = cx.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()));
    assert_eq!(copied.as_deref(), Some(SECOND_VALUE));
    assert!(messages.read_with(cx, |messages, _| messages.entries().is_empty()));

    cx.executor().advance_clock(half);
    assert_eq!(shown_line(cx), None);
}
