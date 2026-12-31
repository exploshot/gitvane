use gpui::prelude::*;
use gpui::{Div, SharedString, Stateful, div};

use crate::atoms::{ActionHandler, action_click, muted_text, press, text_action};
use crate::molecules::name_column;
use crate::theme::ThemeStyle;

pub fn action_cells<A: Clone + 'static, L: Copy + Into<SharedString>>(
    actions: &[(A, L)],
    action_id: impl Fn(L) -> SharedString,
    on_action: &ActionHandler<A>,
) -> Vec<Stateful<Div>> {
    actions
        .iter()
        .map(|(action, label)| {
            text_action(action_id(*label), *label, press(action_click(on_action, action.clone())))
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
    stacked: bool,
) -> Div {
    let label = SharedString::from(label.as_ref().to_owned()).into_any_element();
    let detail = detail.as_ref();
    let cells = action_cells(actions, action_id, on_action);
    let row = div().debug_selector(move || selector).flex().type_primary();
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
