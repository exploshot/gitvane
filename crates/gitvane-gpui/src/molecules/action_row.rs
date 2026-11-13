use gpui::prelude::*;
use gpui::{Div, SharedString, div};

use crate::atoms::{ActionHandler, action_click, muted_text, text_action};
use crate::molecules::name_column;

fn action_cells<A: Clone + 'static>(
    actions: &[(A, &'static str)],
    action_id: impl Fn(&'static str) -> SharedString,
    on_action: &ActionHandler<A>,
) -> Vec<Div> {
    actions
        .iter()
        .map(|(action, label)| {
            let id = action_id(label);
            let selector = id.to_string();
            div().debug_selector(move || selector).child(text_action(
                id,
                *label,
                true,
                action_click(on_action, action.clone()),
            ))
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
    let cells = action_cells(actions, action_id, on_action);
    let row = div().debug_selector(move || selector).flex().text_sm();
    if stacked {
        row.flex_col()
            .gap_1()
            .child(div().min_w_0().child(SharedString::from(label.to_owned())))
            .child(div().min_w_0().child(muted_text(detail.to_owned())))
            .child(div().flex().flex_wrap().gap_3().children(cells))
    } else {
        row.items_center()
            .gap_3()
            .child(name_column().truncate().child(SharedString::from(label.to_owned())))
            .child(div().flex_1().min_w_0().truncate().child(muted_text(detail.to_owned())))
            .children(cells)
    }
}
