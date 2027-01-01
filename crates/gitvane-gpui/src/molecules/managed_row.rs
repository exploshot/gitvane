use crate::molecules::content_layout as layout;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, App, ClickEvent, Div, SharedString, Window, div, px};

use crate::atoms::{
    ActionHandler, ButtonKind, TooltipExt, badge, button, muted_text, press_if, provider_icon,
    section_title, text_action,
};
use crate::copy;
use crate::element_ids::{managed_action_id, managed_row_selector};
use crate::model::{ManagedAction, ManagedCommand, ManagedDetail, ManagedRow};
use crate::molecules::{RowHeading, explained_title, settings_row_frame};
use crate::theme;

pub fn detail_text(row: &ManagedRow) -> String {
    match &row.detail {
        ManagedDetail::Text(text) => text.clone(),
        ManagedDetail::Unset => copy::COMMON_NOT_SET.to_owned(),
    }
}

pub fn value_row(row: &ManagedRow) -> Div {
    layout::row(layout::WIDE)
        .debug_selector({
            let selector = managed_row_selector(&row.id);
            move || selector.clone()
        })
        .items_baseline()
        .py_1()
        .child(div().w(px(theme::SETTINGS_VALUE_LABEL_WIDTH_PX)).flex_none().child(
            explained_title(
                muted_text(row.title.clone()),
                &managed_row_selector(&row.id),
                row.title.clone(),
                row.about,
            ),
        ))
        .child(div().min_w_0().child(section_title(detail_text(row))))
}

pub fn managed_row(row: &ManagedRow, on_command: &ActionHandler<ManagedCommand>) -> Div {
    let selector = managed_row_selector(&row.id);
    let detail = detail_text(row);
    let main = row.actions.iter().any(|action| action.primary);
    let control = |action: &ManagedAction| {
        let handler = Rc::clone(on_command);
        let command = action.command.clone();
        let reason = action.unavailable;
        let id = managed_action_id(&row.id, &action.label);
        let enabled = reason.is_none();
        let click =
            move |_: &ClickEvent, _: &mut Window, cx: &mut App| handler(command.clone(), cx);
        let kind = match action.command {
            ManagedCommand::RemoveAllGuestLayers => Some(ButtonKind::Danger),
            _ => action.primary.then_some(ButtonKind::Secondary),
        };
        match kind {
            Some(kind) => div()
                .ml_4()
                .child(
                    button(kind, id, action.label.clone(), press_if(enabled, click))
                        .when_some(reason, |button, reason| button.hint(reason)),
                )
                .into_any_element(),
            None => text_action(id, action.label.clone(), press_if(enabled, click))
                .when_some(reason, |button, reason| button.hint(reason))
                .into_any_element(),
        }
    };
    let links: Vec<AnyElement> =
        row.actions.iter().filter(|action| main && !action.primary).map(&control).collect();
    let flat = row.actions.iter().filter(|action| action.primary || !main).map(&control);
    let heading = RowHeading {
        badges: row
            .badge
            .map(|(label, tone)| badge(label, tone).into_any_element())
            .into_iter()
            .collect(),
        leading: row.provider.map(|provider| provider_icon(provider).into_any_element()),
        note: row.hint.clone().map(SharedString::from),
        ..RowHeading::new(row.title.clone(), row.about)
    };
    let detail = (!detail.is_empty()).then(|| muted_text(detail).into_any_element());
    let links = (!links.is_empty())
        .then(|| layout::inline(layout::LOOSE).children(links).into_any_element());
    let details = [detail, links].into_iter().flatten();
    settings_row_frame(selector, heading, details, flat)
}
