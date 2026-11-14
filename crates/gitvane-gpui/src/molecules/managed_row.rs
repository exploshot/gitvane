use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, Div, SharedString, div};

use crate::atoms::{
    ActionHandler, IconButtonKind, IconName, icon_button, muted_text, provider_icon, section_title,
    text_action, text_tooltip,
};
use crate::copy;
use crate::element_ids::{managed_action_id, managed_menu_id, managed_row_selector};
use crate::model::{ManagedAction, ManagedCommand, ManagedDetail, ManagedRow, ModelBusy};
use crate::molecules::{
    DropdownAlign, dropdown_host, open_on_arrows, reason_menu_row, settings_row_frame,
};
use crate::theme;

fn menu_control(
    row: &ManagedRow,
    on_command: &ActionHandler<ManagedCommand>,
    busy: &ModelBusy,
    open: bool,
) -> AnyElement {
    let id = managed_menu_id(&row.id);
    let items = || row.actions.iter().filter(|action| !action.primary);
    let enabled = !items().any(|action| busy.blocks(&action.command));
    let toggled = (!open).then(|| row.id.clone());
    let toggle = Rc::clone(on_command);
    let trigger = icon_button(
        id,
        IconName::Ellipsis,
        copy::MODEL_MENU_LABEL,
        IconButtonKind::Compact { enabled },
        move |_, _, cx| toggle(ManagedCommand::SetModelMenu(toggled.clone()), cx),
    );
    let trigger = if enabled {
        let opener = Rc::clone(on_command);
        let opened = Some(row.id.clone());
        open_on_arrows(trigger, open, move |next, cx| {
            opener(ManagedCommand::SetModelMenu(next.then(|| opened.clone()).flatten()), cx)
        })
    } else {
        trigger
    };
    let panel = (open && enabled).then(|| {
        div()
            .flex()
            .flex_col()
            .children(items().map(|action| menu_item(row, action, on_command)))
            .into_any_element()
    });
    let dismiss = Rc::clone(on_command);
    dropdown_host(trigger, panel, theme::MENU_WIDTH_PX, DropdownAlign::End, move |_, _, cx| {
        dismiss(ManagedCommand::SetModelMenu(None), cx)
    })
    .into_any_element()
}

fn menu_item(
    row: &ManagedRow,
    action: &ManagedAction,
    on_command: &ActionHandler<ManagedCommand>,
) -> AnyElement {
    let handler = Rc::clone(on_command);
    let command = action.command.clone();
    reason_menu_row(
        managed_action_id(&row.id, &action.label),
        action.label.clone(),
        action.unavailable.map(SharedString::from),
        None,
        matches!(action.command, ManagedCommand::BeginRemoveModel { .. }),
        move |_, _, cx| {
            handler(ManagedCommand::SetModelMenu(None), cx);
            handler(command.clone(), cx)
        },
    )
    .into_any_element()
}

pub fn managed_row(
    row: &ManagedRow,
    on_command: &ActionHandler<ManagedCommand>,
    busy: &ModelBusy,
    open_menu: Option<&str>,
) -> Div {
    let selector = managed_row_selector(&row.id);
    let detail = match &row.detail {
        ManagedDetail::Text(text) => text.clone(),
        ManagedDetail::Unset => copy::VALUE_UNSET.to_owned(),
    };
    let flat = row.actions.iter().filter(|action| action.primary || !row.menu).map(|action| {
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
    let menu =
        row.menu.then(|| menu_control(row, on_command, busy, open_menu == Some(row.id.as_str())));
    settings_row_frame(selector, details, flat.map(IntoElement::into_any_element).chain(menu))
}
