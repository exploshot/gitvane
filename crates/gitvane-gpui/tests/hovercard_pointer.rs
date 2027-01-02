use std::cell::RefCell;
use std::rc::Rc;

use gitvane_gpui::molecules::hovercard_host;
use gitvane_gpui::theme;
use gpui::{
    Context, IntoElement, Modifiers, ParentElement, Render, Styled, TestAppContext, Window, div,
    point, px,
};

use crate::support;

const ANCHOR_PX: f32 = 100.0;
const EDGE_PX: f32 = 2.0;
const INSIDE_PX: f32 = 40.0;
const PANEL_WIDTH_PX: f32 = 200.0;
const PANEL_HEIGHT_PX: f32 = 120.0;

struct Host {
    hovers: Rc<RefCell<Vec<bool>>>,
}

impl Render for Host {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let hovers = Rc::clone(&self.hovers);
        div().size_full().child(hovercard_host(
            div().h(px(PANEL_HEIGHT_PX)).into_any_element(),
            PANEL_WIDTH_PX,
            point(px(ANCHOR_PX), px(ANCHOR_PX)),
            Box::new(move |hovered, _, _| hovers.borrow_mut().push(*hovered)),
            None,
        ))
    }
}

#[test]
fn the_pointer_stays_on_a_hover_card_from_its_edge_to_its_content() {
    let mut cx = TestAppContext::single();
    cx.executor().allow_parking();
    cx.update(gpui_component::init);
    let hovers = Rc::new(RefCell::new(Vec::new()));
    let seen = Rc::clone(&hovers);
    let (_, window) = cx.add_window_view(move |_, _| Host { hovers: seen });
    support::redraw(window);

    let edge = ANCHOR_PX + EDGE_PX;
    window.simulate_mouse_move(point(px(edge), px(edge)), None, Modifiers::default());
    window.run_until_parked();
    assert_eq!(*hovers.borrow(), [true]);

    let inside = point(
        px(ANCHOR_PX + theme::HOVERCARD_OFFSET_X_PX + INSIDE_PX),
        px(ANCHOR_PX + theme::HOVERCARD_OFFSET_Y_PX + INSIDE_PX),
    );
    window.simulate_mouse_move(inside, None, Modifiers::default());
    window.run_until_parked();
    assert_eq!(*hovers.borrow(), [true]);
}
