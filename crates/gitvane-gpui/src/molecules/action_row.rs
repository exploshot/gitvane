use gpui::prelude::*;
use gpui::{Div, SharedString, div};

use crate::atoms::{ActionHandler, action_click, muted_text, text_action};
use crate::molecules::name_column;

pub fn action_row<A: Clone + 'static>(
    selector: String,
    label: &str,
    detail: &str,
    actions: &[(A, &'static str)],
    action_id: impl Fn(&'static str) -> SharedString,
    on_action: &ActionHandler<A>,
) -> Div {
    div()
        .debug_selector(move || selector)
        .flex()
        .items_center()
        .gap_3()
        .text_sm()
        .child(name_column().truncate().child(SharedString::from(label.to_owned())))
        .child(div().flex_1().min_w_0().child(muted_text(detail.to_owned())))
        .children(actions.iter().map(|(action, label)| {
            let id = action_id(label);
            let selector = id.to_string();
            div().debug_selector(move || selector).flex_shrink_0().child(text_action(
                id,
                *label,
                true,
                action_click(on_action, action.clone()),
            ))
        }))
}
