use std::cell::RefCell;
use std::rc::Rc;

use crate::support;
use gitvane_gpui::atoms::{control, press};
use gitvane_gpui::theme::{self, AppearanceDraft};
use gpui::prelude::*;
use gpui::{
    Context, KeyUpEvent, Keystroke, Role, TestAppContext, VisualTestContext, Window, div, px,
};

const SIZES: [(u8, f32); 3] = [(12, 24.0), (13, 26.0), (18, 36.0)];
const STANDARD_PX: f32 = 26.0;
const TOLERANCE_PX: f32 = 0.001;

struct ListHost {
    picked: Rc<RefCell<usize>>,
    listed: Rc<RefCell<usize>>,
}

impl Render for ListHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let (picked, listed) = (Rc::clone(&self.picked), Rc::clone(&self.listed));
        div().on_key_down(move |_, _, _| *listed.borrow_mut() += 1).child(control(
            div().w(px(100.)).h(px(24.)),
            "reach-button",
            Role::Button,
            "button",
            press(move |_, _, _| *picked.borrow_mut() += 1),
        ))
    }
}

fn key(window: &mut VisualTestContext, name: &'static str) {
    window.simulate_keystrokes(name);
    window.simulate_event(KeyUpEvent { keystroke: Keystroke::parse(name).expect("keystroke") });
    support::redraw(window);
}

#[gpui::test]
fn activating_a_focused_control_leaves_its_container_alone(cx: &mut TestAppContext) {
    let picked = Rc::new(RefCell::new(0));
    let listed = Rc::new(RefCell::new(0));
    let host = ListHost { picked: Rc::clone(&picked), listed: Rc::clone(&listed) };
    let (_, window) = cx.add_window_view(move |_, _| host);
    window.update(|window, _| window.activate_window());
    support::redraw(window);
    window.update(|window, cx| window.focus_next(cx));
    support::redraw(window);
    key(window, "enter");
    key(window, "space");
    assert_eq!((*picked.borrow(), *listed.borrow()), (2, 0));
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
