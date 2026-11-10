use std::rc::Rc;

use gpui::prelude::*;
use gpui::{Div, div, rgb};

use crate::atoms::{ActionHandler, muted_text, section_title, text_action};
use crate::copy;
use crate::element_ids::{managed_action_id, managed_row_selector};
use crate::model::{ManagedCommand, ManagedDetail, ManagedRow};
use crate::theme;

pub fn managed_row(row: &ManagedRow, on_command: &ActionHandler<ManagedCommand>) -> Div {
    let selector = managed_row_selector(&row.id);
    let detail = match &row.detail {
        ManagedDetail::Text(text) => text.clone(),
        ManagedDetail::Unset => copy::VALUE_UNSET.to_owned(),
    };
    let actions = row.actions.iter().map(|action| {
        let handler = Rc::clone(on_command);
        let command = action.command.clone();
        text_action(
            managed_action_id(&row.id, &action.label),
            action.label.clone(),
            true,
            move |_, _, cx| handler(command.clone(), cx),
        )
    });
    div()
        .debug_selector(move || selector.clone())
        .flex()
        .items_center()
        .justify_between()
        .gap_4()
        .py_3()
        .border_b_1()
        .border_color(rgb(theme::palette().border))
        .child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .min_w_0()
                .child(section_title(row.title.clone()))
                .child(muted_text(detail)),
        )
        .child(div().flex().items_center().gap_3().children(actions))
}
