use gitvane_gpui::{copy, messages::MessageCentre, views::open_external};
use gpui::{AppContext, TestAppContext};

#[test]
fn grouped_browser_refusals_deduplicate_and_dismiss_without_clearing_other_messages() {
    let mut cx = TestAppContext::single();
    let messages = cx.new(|_| MessageCentre::new());
    cx.update(|cx| {
        messages.update(cx, |messages, cx| messages.push(copy::ISSUE_OPEN_FAILED, None, cx));
        for _ in 0..2 {
            open_external(
                Ok(None),
                copy::ACCOUNT_SIGN_IN_OPEN_FAILED,
                &messages,
                Some(copy::ACCOUNT_GITVANE_GROUP),
                cx,
            );
        }
    });
    messages.read_with(&cx, |messages, _| assert_eq!(messages.entries().len(), 2));
    messages
        .update(&mut cx, |messages, cx| messages.dismiss_group(copy::ACCOUNT_GITVANE_GROUP, cx));
    messages.read_with(&cx, |messages, _| {
        assert_eq!(messages.entries().len(), 1);
        assert_eq!(messages.entries()[0].summary.as_ref(), copy::ISSUE_OPEN_FAILED);
    });
    assert_eq!(cx.opened_url(), None);
}
