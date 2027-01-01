use std::cell::RefCell;
use std::rc::Rc;

use crate::support;
use gitvane_gpui::atoms::{control, press};
use gitvane_gpui::theme::{self, AppearanceDraft};
use gpui::prelude::*;
use gpui::{
    Context, Entity, KeyUpEvent, Keystroke, Role, TestAppContext, VisualTestContext, Window, div,
    px,
};
use gpui_component::input::{Input, InputState, Undo};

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

struct DictationHost(Entity<InputState>);

impl Render for DictationHost {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div().child(Input::new(&self.0))
    }
}

#[gpui::test]
fn dictated_text_replaces_the_selection_in_one_undo_step(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let (host, window) = cx.add_window_view(|window, cx| {
        DictationHost(cx.new(|cx| InputState::new(window, cx).default_value("ab")))
    });
    let input = host.read_with(window, |host, _| host.0.clone());
    let read = |window: &mut VisualTestContext| input.read_with(window, |state, _| state.value());
    let dictate = |window: &mut VisualTestContext, text: &str| {
        window.update(|window, cx| {
            input.update(cx, |state, cx| state.replace_selected_text(text, window, cx));
        });
    };
    window.update(|window, cx| input.update(cx, |state, cx| state.focus(window, cx)));
    support::redraw(window);

    input.update(window, |state, cx| state.set_selected_range(1..1, cx));
    dictate(window, "one\ntwo");
    assert_eq!(read(window), "aonetwob");
    input.update(window, |state, cx| state.set_selected_range(1..7, cx));
    dictate(window, "-");
    assert_eq!(read(window), "a-b");
    window.dispatch_action(Undo);
    assert_eq!(read(window), "aonetwob");

    window.update(|window, cx| {
        input.update(cx, |state, cx| {
            state.set_readonly(true, cx);
            state.replace_selected_text("refused", window, cx);
        });
    });
    assert_eq!(read(window), "aonetwob");
}
