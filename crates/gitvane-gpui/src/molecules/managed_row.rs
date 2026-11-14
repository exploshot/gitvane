use std::rc::Rc;

use gpui::prelude::*;
use gpui::{Div, div};

use crate::atoms::{
    ActionHandler, muted_text, provider_icon, section_title, text_action, text_tooltip,
};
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
        let reason = action.unavailable;
        text_action(
            managed_action_id(&row.id, &action.label),
            action.label.clone(),
            reason.is_none() && !busy.blocks(&action.command),
            move |_, _, cx| handler(command.clone(), cx),
        )
        .when_some(reason, |button, reason| button.tooltip(text_tooltip(reason)))
    });
    let text = [
        section_title(row.title.clone()).into_any_element(),
        muted_text(detail).into_any_element(),
    ];
    let details = match row.provider {
        Some(kind) => vec![
            div()
                .flex()
                .items_center()
                .gap_3()
                .min_w_0()
                .child(provider_icon(kind))
                .child(div().flex().flex_col().gap_1().min_w_0().children(text))
                .into_any_element(),
        ],
        None => text.into(),
    };
    settings_row_frame(selector, details, actions.map(IntoElement::into_any_element))
}
