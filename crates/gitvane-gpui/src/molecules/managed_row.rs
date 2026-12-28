use crate::molecules::content_layout as layout;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, App, ClickEvent, Div, SharedString, Window, div, px};

use crate::atoms::{
    ActionHandler, ButtonKind, IconButtonKind, IconName, TooltipExt, action_click, badge, button,
    icon_button, muted_text, press_if, provider_icon, section_title, text_action,
};
use crate::copy;
use crate::element_ids::{managed_action_id, managed_menu_id, managed_row_selector};
use crate::model::{ManagedAction, ManagedCommand, ManagedDetail, ManagedRow, ModelBusy};
use crate::molecules::{
    DropdownAlign, RowHeading, dropdown_host, explained_title, open_on_arrows, reason_menu_row,
    settings_row_frame,
};
use crate::theme;
use gpui_base::v_flex;

pub fn detail_text(row: &ManagedRow) -> String {
    match &row.detail {
        ManagedDetail::Text(text) => text.clone(),
        ManagedDetail::Unset => copy::VALUE_UNSET.to_owned(),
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
    let opener = action_click(on_command, ManagedCommand::SetModelMenu(Some(row.id.clone())));
    let trigger = icon_button(
        id.clone(),
        IconName::Ellipsis,
        copy::MODEL_MENU_LABEL,
        IconButtonKind::Compact,
        press_if(enabled, move |_, _, cx| {
            toggle(ManagedCommand::SetModelMenu(toggled.clone()), cx)
        }),
    );
    let trigger = trigger.when(enabled, |trigger| open_on_arrows(trigger, open, opener));
    let panel = (open && enabled).then(|| {
        v_flex()
            .children(items().map(|action| menu_item(row, action, on_command)))
            .into_any_element()
    });
    let dismiss = Rc::clone(on_command);
    dropdown_host(id, trigger, panel, theme::MENU_WIDTH_PX, DropdownAlign::End, move |_, _, cx| {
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
    let id = managed_action_id(&row.id, &action.label);
    let entry = reason_menu_row(
        id.clone(),
        action.label.clone(),
        action.unavailable.map(SharedString::from),
        None,
        matches!(action.command, ManagedCommand::BeginRemoveModel { .. }),
        move |_, _, cx| {
            handler(ManagedCommand::SetModelMenu(None), cx);
            handler(command.clone(), cx)
        },
    );
    let about = copy::menu_about(&action.command);
    explained_title(entry.flex_1(), &id, action.label.clone(), about).into_any_element()
}

pub fn managed_row(
    row: &ManagedRow,
    on_command: &ActionHandler<ManagedCommand>,
    busy: &ModelBusy,
    open_menu: Option<&str>,
) -> Div {
    let selector = managed_row_selector(&row.id);
    let detail = detail_text(row);
    let main = !row.menu && row.actions.iter().any(|action| action.primary);
    let control = |action: &ManagedAction| {
        let handler = Rc::clone(on_command);
        let command = action.command.clone();
        let reason = action.unavailable;
        let id = managed_action_id(&row.id, &action.label);
        let enabled = reason.is_none() && !busy.blocks(&action.command);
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
    let flat =
        row.actions.iter().filter(|action| action.primary || (!row.menu && !main)).map(&control);
    let heading = RowHeading {
        badges: row
            .badge
            .map(|(label, tone)| badge(label, tone).into_any_element())
            .into_iter()
            .collect(),
        leading: row.provider.map(|provider| provider_icon(provider).into_any_element()),
        ..RowHeading::new(row.title.clone(), row.about)
    };
    let detail = (!detail.is_empty()).then(|| match &row.hint {
        Some(hint) => div()
            .id(SharedString::from(selector.clone()))
            .child(muted_text(detail))
            .hint(hint.clone())
            .into_any_element(),
        None => muted_text(detail).into_any_element(),
    });
    let links = (!links.is_empty())
        .then(|| layout::inline(layout::LOOSE).children(links).into_any_element());
    let details = [detail, links].into_iter().flatten();
    let menu =
        row.menu.then(|| menu_control(row, on_command, busy, open_menu == Some(row.id.as_str())));
    settings_row_frame(selector, heading, details, flat.chain(menu))
}
