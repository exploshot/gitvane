use std::rc::Rc;

use gpui::Div;
use gpui::prelude::*;

use crate::atoms::{ActionHandler, muted_text, section_title, text_action};
use crate::copy;
use crate::element_ids::{managed_action_id, managed_row_selector};
use crate::model::{ManagedCommand, ManagedDetail, ManagedRow, ModelBusy};
use crate::molecules::settings_row_frame;

pub fn managed_row(
    row: &ManagedRow,
    on_command: &ActionHandler<ManagedCommand>,
    busy: &ModelBusy,
) -> Div {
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
            !busy.blocks(&action.command),
            move |_, _, cx| handler(command.clone(), cx),
        )
    });
    settings_row_frame(
        selector,
        [
            section_title(row.title.clone()).into_any_element(),
            muted_text(detail).into_any_element(),
        ],
        actions.map(IntoElement::into_any_element),
    )
}
