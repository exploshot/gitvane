use gitvane_gpui::atoms::info_hint;
use gitvane_gpui::element_ids::info_card_id;
use gitvane_gpui::theme;
use gpui::prelude::*;
use gpui::{Context, TestAppContext, VisualTestContext, Window, div, px};

use crate::support;

const HINT_ID: &str = "test-about";
const AWAY_FROM_POINTER_PX: f32 = 40.0;
const PARAGRAPHS: &[&str] = &["First paragraph.", "Second paragraph."];

struct HintHost;

impl Render for HintHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().p(px(AWAY_FROM_POINTER_PX)).child(info_hint(HINT_ID, "About", PARAGRAPHS))
    }
}

fn host(cx: &mut TestAppContext) -> &mut VisualTestContext {
    cx.update(gpui_component::init);
    let (_, window) = cx.add_window_view(|_, _| HintHost);
    window.update(|window, _| window.activate_window());
    support::redraw(window);
    window
}

fn card_width(window: &mut VisualTestContext) -> Option<f32> {
    support::redraw(window);
    support::redraw(window);
    support::bounds(window, info_card_id(HINT_ID).to_string())
        .map(|card| f32::from(card.size.width))
}

#[test]
fn focus_opens_the_card_with_its_text_and_escape_closes_it() {
    let mut cx = TestAppContext::single();
    let window = host(&mut cx);
    assert_eq!(card_width(window), None);

    window.update(|window, cx| window.focus_next(cx));
    assert_eq!(card_width(window), Some(f32::from(px(theme::INFO_CARD_WIDTH_PX))));

    window.simulate_keystrokes("escape");
    assert_eq!(card_width(window), None);
}
