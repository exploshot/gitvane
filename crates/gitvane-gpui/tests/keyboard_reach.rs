use std::cell::RefCell;
use std::rc::Rc;

use crate::support;
use gitvane_gpui::atoms::{control, press, row_list};
use gitvane_gpui::shortcuts::FocusNext;
use gitvane_gpui::theme::{self, AppearanceDraft};
use gpui::prelude::*;
use gpui::{
    Context, KeyBinding, KeyUpEvent, Keystroke, Role, TestAppContext, VisualTestContext, Window,
    div, px,
};

const ROWS: usize = 3;
const AFTER: usize = ROWS;
const SIZES: [(u8, f32); 3] = [(12, 24.0), (13, 26.0), (18, 36.0)];
const STANDARD_PX: f32 = 26.0;
const TOLERANCE_PX: f32 = 0.001;

struct RowsHost {
    picked: Rc<RefCell<Vec<usize>>>,
}

impl Render for RowsHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let row = |index: usize| {
            let picked = Rc::clone(&self.picked);
            control(
                div().w(px(100.)).h(px(24.)),
                ("reach-row", index),
                Role::Button,
                "row",
                press(move |_, _, _| picked.borrow_mut().push(index)),
            )
        };
        div()
            .on_action(|_: &FocusNext, window, cx| window.focus_next(cx))
            .child(row_list(div().children((0..ROWS).map(row))))
            .child(row(AFTER))
    }
}

fn key(window: &mut VisualTestContext, name: &'static str) {
    window.simulate_keystrokes(name);
    window.simulate_event(KeyUpEvent { keystroke: Keystroke::parse(name).expect("keystroke") });
    support::redraw(window);
}

#[gpui::test]
fn a_row_list_is_one_tab_stop_walked_with_arrows(cx: &mut TestAppContext) {
    cx.update(|cx| cx.bind_keys([KeyBinding::new("tab", FocusNext, None)]));
    let picked = Rc::new(RefCell::new(Vec::new()));
    let seen = Rc::clone(&picked);
    let (_, window) = cx.add_window_view(move |_, _| RowsHost { picked: seen });
    window.update(|window, _| window.activate_window());
    support::redraw(window);
    window.update(|window, cx| window.focus_next(cx));
    support::redraw(window);
    for keys in [&[][..], &["down"], &["down"], &["down"], &["up"], &["tab"]] {
        for name in keys {
            key(window, name);
        }
        key(window, "enter");
    }
    assert_eq!(*picked.borrow(), [0, 1, 2, 2, 1, AFTER]);
}

#[gpui::test]
fn shared_sizes_follow_the_text_size(cx: &mut TestAppContext) {
    for (font_px, expected) in SIZES {
        cx.update(|cx| theme::preview(AppearanceDraft::FontSize(font_px), cx));
        assert!((theme::sized(STANDARD_PX) - expected).abs() < TOLERANCE_PX, "{font_px}");
    }
    cx.update(theme::revert_preview);
    assert_eq!(theme::sized(theme::COMMIT_ROW_HEIGHT_PX), theme::COMMIT_ROW_HEIGHT_PX);
}
