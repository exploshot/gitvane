use std::cell::RefCell;
use std::rc::Rc;

use gitvane_gpui::model::TerminalTabs;
use gitvane_gpui::views::{TerminalView, TerminalViewEvent};
use gpui::{AppContext, TestAppContext};

use crate::support;

const DICTATION_FONT_PX: f32 = 13.0;

#[test]
fn turning_the_setting_off_sends_a_plain_multiline_paste_without_asking() {
    let mut tabs = TerminalTabs::new();
    let id = tabs.open(support::terminal_request()).expect("tab opens");
    let session = tabs.tab(id).expect("tab exists").session().cloned().expect("session");

    assert!(session.paste("one\ntwo", true).expect("paste accepted").is_some());
    assert!(session.paste("one\ntwo", false).expect("paste accepted").is_none());
}

#[test]
fn invisible_characters_keep_asking_even_when_the_setting_is_off() {
    let mut tabs = TerminalTabs::new();
    let id = tabs.open(support::terminal_request()).expect("tab opens");
    let session = tabs.tab(id).expect("tab exists").session().cloned().expect("session");

    let preview = session
        .paste("one\u{202e}two", false)
        .expect("paste accepted")
        .expect("invisible characters still ask");
    assert!(preview.invisible_char_count > 0);
}

#[test]
fn typed_multiline_text_only_drops_the_line_count_question_when_the_setting_is_off() {
    let mut tabs = TerminalTabs::new();
    let id = tabs.open(support::terminal_request()).expect("tab opens");
    let session = tabs.tab(id).expect("tab exists").session().cloned().expect("session");

    assert!(session.send_text("one\ntwo", true).is_err());
    session.send_text("one\ntwo", false).expect("plain multiline text is accepted without asking");
    assert!(session.send_text("one\u{202e}two", false).is_err());
}

#[gpui::test]
fn dictated_text_takes_the_paste_question(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let mut tabs = TerminalTabs::new();
    let id = tabs.open(support::terminal_request()).expect("tab opens");
    let session = tabs.tab(id).expect("tab exists").session().cloned().expect("session");
    let view = cx.new(|cx| TerminalView::new(id, session, DICTATION_FONT_PX, cx));
    let asked: Rc<RefCell<Vec<String>>> = Rc::default();
    let heard = Rc::clone(&asked);
    let _listening = cx.update(|cx| {
        cx.subscribe(&view, move |_, event: &TerminalViewEvent, _| {
            if let TerminalViewEvent::PasteNeedsConfirmation(request) = event {
                heard.borrow_mut().push(request.text.clone());
            }
        })
    });

    view.update(cx, |view, cx| view.replace_selected_text("echo one\necho two\n", cx));
    cx.run_until_parked();

    assert_eq!(*asked.borrow(), ["echo one\necho two\n"]);
}
