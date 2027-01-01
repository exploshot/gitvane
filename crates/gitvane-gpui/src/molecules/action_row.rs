use gpui::prelude::*;
use gpui::{Div, SharedString, Stateful, div};
use gpui_base::v_flex;

use crate::atoms::{ActionHandler, TooltipExt, action_click, muted_text, press_if, text_action};
use crate::theme::ThemeStyle;

pub fn action_cells<A: Clone + 'static, L: Copy + Into<SharedString>>(
    actions: &[(A, L)],
    action_id: impl Fn(L) -> SharedString,
    on_action: &ActionHandler<A>,
    refused: impl Fn(&A) -> Option<SharedString>,
) -> Vec<Stateful<Div>> {
    actions
        .iter()
        .map(|(action, label)| {
            let reason = refused(action);
            let click = action_click(on_action, action.clone());
            text_action(action_id(*label), *label, press_if(reason.is_none(), click))
                .when_some(reason, |cell, reason| cell.hint(reason))
        })
        .collect()
}

pub fn action_row<A: Clone + 'static, L: Copy + Into<SharedString>>(
    selector: String,
    label: impl AsRef<str>,
    detail: impl AsRef<str>,
    actions: &[(A, L)],
    action_id: impl Fn(L) -> SharedString,
    on_action: &ActionHandler<A>,
    refused: impl Fn(&A) -> Option<SharedString>,
) -> Div {
    let label = SharedString::from(label.as_ref().to_owned()).into_any_element();
    let detail = detail.as_ref();
    let cells = action_cells(actions, action_id, on_action, refused);
    v_flex()
        .debug_selector(move || selector)
        .type_primary()
        .gap_1()
        .child(div().min_w_0().child(label))
        .children(
            (!detail.is_empty()).then(|| div().min_w_0().child(muted_text(detail.to_owned()))),
        )
        .children((!cells.is_empty()).then(|| div().flex().flex_wrap().gap_3().children(cells)))
}
