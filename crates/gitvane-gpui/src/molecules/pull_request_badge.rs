use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{ClickEvent, Div, FocusHandle, Stateful, px, rgb};

use crate::atoms::{HoverHandler, focus_ring, meta_text, pull_request_state_icon};
use crate::copy;
use crate::element_ids::{KEY_ENTER, KEY_ESCAPE, KEY_SPACE, pull_request_badge_id};
use crate::model::PullRequestRowView;
use crate::theme;

pub struct PullRequestBadgeHandlers {
    pub on_hover: HoverHandler,
    pub on_dismiss: crate::molecules::DismissHandler,
    pub on_open: crate::molecules::DismissHandler,
    pub focus: FocusHandle,
    pub row_focus: FocusHandle,
}

pub fn pull_request_badge(row: &PullRequestRowView) -> Div {
    layout::inline(px(theme::SPACE_4_PX))
        .flex_none()
        .children(
            row.detail.state.as_ref().map(|state| pull_request_state_icon(state, row.detail.draft)),
        )
        .child(meta_text(copy::pr_number(row.number)).text_color(rgb(theme::palette().text)))
}

pub fn pull_request_badge_trigger(
    row: &PullRequestRowView,
    handlers: PullRequestBadgeHandlers,
) -> Stateful<Div> {
    let PullRequestBadgeHandlers { on_hover, on_dismiss, on_open, focus, row_focus } = handlers;
    let on_hover = std::rc::Rc::new(on_hover);
    let opener = std::rc::Rc::clone(&on_hover);
    let on_enter = std::rc::Rc::clone(&on_open);
    let badge = pull_request_badge(row)
        .id(pull_request_badge_id(&row.key))
        .cursor_pointer()
        .hover(|badge| badge.bg(rgb(theme::palette().wash_hover)))
        .on_click(move |event, _, cx| {
            cx.stop_propagation();
            if matches!(event, ClickEvent::Mouse(_)) {
                on_open(cx)
            }
        })
        .on_key_down(move |event, window, cx| {
            match event.keystroke.key.as_str() {
                KEY_ESCAPE => {
                    on_dismiss(cx);
                    window.focus(&row_focus, cx);
                }
                KEY_ENTER => on_enter(cx),
                KEY_SPACE => opener(&true, window, cx),
                _ => return,
            }
            cx.stop_propagation();
        });
    focus_ring(badge, &focus)
        .aria_label(copy::pr_badge_label(row.number, &row.title))
        .on_hover(move |hovered, window, cx| on_hover(hovered, window, cx))
}
