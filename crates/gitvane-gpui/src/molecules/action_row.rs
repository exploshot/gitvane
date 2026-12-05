use gpui::prelude::*;
use gpui::{AnyElement, Div, SharedString, Stateful, div};

use crate::atoms::{ActionHandler, action_click, muted_text, press, text_action};
use crate::molecules::name_column;

pub fn action_cells<A: Clone + 'static>(
    actions: &[(A, &'static str)],
    action_id: impl Fn(&'static str) -> SharedString,
    on_action: &ActionHandler<A>,
) -> Vec<Stateful<Div>> {
    actions
        .iter()
        .map(|(action, label)| {
            text_action(action_id(label), *label, press(action_click(on_action, action.clone())))
        })
        .collect()
}

pub fn action_row<A: Clone + 'static>(
    selector: String,
    label: &str,
    detail: &str,
    actions: &[(A, &'static str)],
    action_id: impl Fn(&'static str) -> SharedString,
    on_action: &ActionHandler<A>,
    stacked: bool,
) -> Div {
    action_row_with_label(
        selector,
        SharedString::from(label.to_owned()).into_any_element(),
        detail,
        actions,
        action_id,
        on_action,
        stacked,
    )
}

pub fn action_row_with_label<A: Clone + 'static>(
    selector: String,
    label: AnyElement,
    detail: &str,
    actions: &[(A, &'static str)],
    action_id: impl Fn(&'static str) -> SharedString,
    on_action: &ActionHandler<A>,
    stacked: bool,
) -> Div {
    let cells = action_cells(actions, action_id, on_action);
    let row = div().debug_selector(move || selector).flex().text_sm();
    if stacked {
        row.flex_col()
            .gap_1()
            .child(div().min_w_0().child(label))
            .children(
                (!detail.is_empty()).then(|| div().min_w_0().child(muted_text(detail.to_owned()))),
            )
            .children((!cells.is_empty()).then(|| div().flex().flex_wrap().gap_3().children(cells)))
    } else {
        row.items_center()
            .gap_3()
            .child(name_column().truncate().child(label))
            .child(div().flex_1().min_w_0().truncate().child(muted_text(detail.to_owned())))
            .children(cells)
    }
}

pub fn outlined_card() -> Div {
    gpui_base::v_flex()
        .rounded_md()
        .border_1()
        .border_color(gpui::rgb(crate::theme::palette().border))
}
