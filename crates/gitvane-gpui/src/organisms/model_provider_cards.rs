use crate::symbols;
use gpui::prelude::*;
use gpui::{AnyElement, Div, Role, SharedString, Stateful, div, px, rgb};
use gpui_base::v_flex;

use crate::atoms::{
    ActionHandler, ButtonKind, ClickHandler, IconButtonKind, IconName, IconSize, TooltipExt,
    action_click, button, control_button, hinted_icon_button, icon_button, icon_sized, muted_text,
    named, press_if, section_title, spinner, text_action,
};
use crate::copy::{self, About};
use crate::element_ids::{
    MODEL_ADD_ACCOUNT_ID, MODEL_CAPACITY_ID, MODEL_OFFER_IDS, MODEL_THIS_COMPUTER_SUFFIX,
    MODEL_VIRTUAL_MACHINE_SUFFIX, managed_action_id, managed_menu_id, managed_row_selector,
};
use crate::model::{CardMark, ManagedAction, ManagedCommand, ManagedRow, ModelBusy};
use crate::molecules::content_layout as layout;
use crate::molecules::{
    DropdownAlign, PanelWidth, detail_text, dropdown_host, explained_menu_row, explained_title,
    open_on_arrows, outlined_card, reason_menu_row,
};
use crate::theme;

pub struct ProviderCards<'a> {
    pub rows: &'a [ManagedRow],
    pub busy: &'a ModelBusy,
    pub menu: Option<&'a str>,
    pub on_command: &'a ActionHandler<ManagedCommand>,
}

impl ProviderCards<'_> {
    fn offers(&self) -> impl Iterator<Item = &ManagedRow> {
        self.rows.iter().filter(|row| MODEL_OFFER_IDS.contains(&row.id.as_str()))
    }

    fn click(&self, action: &ManagedAction) -> Option<ClickHandler> {
        let enabled = action.unavailable.is_none() && !self.busy.blocks(&action.command);
        press_if(enabled, action_click(self.on_command, action.command.clone()))
    }
}

fn signing(row: &ManagedRow) -> bool {
    row.card == Some(CardMark::SigningIn)
}

fn control(cards: &ProviderCards, row: &ManagedRow, action: &ManagedAction) -> AnyElement {
    let id = managed_action_id(&row.id, &action.label);
    let click = cards.click(action);
    match action.command {
        ManagedCommand::CancelModelLogin(_) => {
            text_action(id, action.label.clone(), click).into_any_element()
        }
        ManagedCommand::OpenLink(_) => icon_button(
            id,
            IconName::ExternalLink,
            copy::MODEL_ACTION_OPEN_SIGN_IN,
            IconButtonKind::Compact,
            click,
        )
        .into_any_element(),
        ManagedCommand::CopyText(..) => {
            let label = copy::MODEL_ACTION_COPY_LOGIN;
            let hint: Vec<&str> =
                [Some(label.as_str()), row.hint.as_deref()].into_iter().flatten().collect();
            let hint = hint.join(symbols::DOT_SEPARATOR);
            hinted_icon_button(id, IconName::Copy, label, hint, IconButtonKind::Compact, click)
                .into_any_element()
        }
        _ => button(ButtonKind::Secondary, id, action.label.clone(), click)
            .when_some(action.unavailable, |button, reason| button.hint(reason))
            .into_any_element(),
    }
}

fn state(row: &ManagedRow) -> Div {
    let palette = theme::palette();
    let mark = match row.card {
        Some(CardMark::SigningIn) => {
            let id = SharedString::from(managed_row_selector(&row.id));
            Some(spinner(id, IconSize::Status, palette.accent))
        }
        Some(CardMark::SignedIn) => {
            Some(icon_sized(IconName::Check, IconSize::Status, palette.success).into_any_element())
        }
        _ => None,
    };
    layout::inline(layout::COMPACT)
        .min_w_0()
        .children(mark)
        .child(muted_text(detail_text(row)).truncate())
}

fn half(
    cards: &ProviderCards,
    key: &str,
    (title, glyph, about): (&'static str, IconName, &'static About),
    row: Option<&ManagedRow>,
) -> Div {
    let selector = managed_row_selector(key);
    let shown = match row {
        Some(row) => state(row),
        None => div().child(muted_text(copy::MODEL_NOT_AVAILABLE)),
    };
    let controls = row.into_iter().flat_map(|row| {
        row.actions
            .iter()
            .filter(move |action| action.primary || signing(row))
            .map(move |action| control(cards, row, action))
    });
    layout::inline(layout::NORMAL)
        .flex_1()
        .flex_basis(px(theme::MODEL_SIGN_IN_HALF_BASIS_PX))
        .min_w_0()
        .min_h(px(theme::sized(theme::BUTTON_H_PX)))
        .child(icon_sized(glyph, IconSize::Card, theme::palette().text_secondary))
        .child(explained_title(section_title(title), &selector, title, about))
        .child(layout::flexible().flex().justify_end().child(shown))
        .children(controls)
        .debug_selector(move || selector.clone())
}

fn dropdown(
    cards: &ProviderCards,
    key: &str,
    (id, width_px): (SharedString, f32),
    items: Option<Vec<AnyElement>>,
    trigger: impl FnOnce(Option<ClickHandler>) -> Stateful<Div>,
) -> AnyElement {
    let enabled = items.is_some();
    let open = enabled && cards.menu == Some(key);
    let toggled = ManagedCommand::SetModelMenu((!open).then(|| key.to_owned()));
    let button = trigger(press_if(enabled, action_click(cards.on_command, toggled)));
    let opener = ManagedCommand::SetModelMenu(Some(key.to_owned()));
    let opener = action_click(cards.on_command, opener);
    let button = button.when(enabled, |button| open_on_arrows(button, open, opener));
    let panel = items.filter(|_| open).map(|items| v_flex().children(items).into_any_element());
    let dismiss = action_click(cards.on_command, ManagedCommand::SetModelMenu(None));
    let width = PanelWidth::AtLeast(width_px);
    dropdown_host(id, button, panel, width, DropdownAlign::End, move |_, window, cx| {
        dismiss(&Default::default(), window, cx)
    })
    .into_any_element()
}

fn menu_entry(
    cards: &ProviderCards,
    row: &ManagedRow,
    action: &ManagedAction,
    note: Option<SharedString>,
    about: &'static About,
) -> AnyElement {
    let id = managed_action_id(&row.id, &action.label);
    let close = action_click(cards.on_command, ManagedCommand::SetModelMenu(None));
    let run = action_click(cards.on_command, action.command.clone());
    let entry = reason_menu_row(
        id.clone(),
        action.label.clone(),
        action.unavailable.map(SharedString::from),
        note,
        matches!(action.command, ManagedCommand::BeginRemoveModel { .. }),
        move |event, window, cx| {
            close(event, window, cx);
            run(event, window, cx)
        },
    );
    explained_menu_row(entry, &id, action.label.clone(), about).into_any_element()
}

fn account_menu(
    cards: &ProviderCards,
    account: &ManagedRow,
    halves: [Option<&ManagedRow>; 2],
) -> AnyElement {
    let entries: Vec<(&ManagedRow, &ManagedAction)> = halves
        .into_iter()
        .flatten()
        .filter(|row| !signing(row))
        .flat_map(|row| row.actions.iter().filter(|action| !action.primary).map(move |a| (row, a)))
        .chain(account.actions.iter().map(|action| (account, action)))
        .collect();
    let enabled = !account.actions.is_empty()
        && !entries.iter().any(|(_, action)| cards.busy.blocks(&action.command));
    let items = enabled.then(|| {
        entries
            .into_iter()
            .map(|(row, action)| {
                menu_entry(cards, row, action, None, copy::menu_about(&action.command))
            })
            .collect()
    });
    let id = managed_menu_id(&account.id);
    let host = (id.clone(), theme::TAB_MENU_WIDTH_PX);
    dropdown(cards, &account.id, host, items, |click| {
        icon_button(id, IconName::Ellipsis, copy::MODEL_MENU_LABEL, IconButtonKind::Compact, click)
    })
}

fn icon_tile(glyph: IconName) -> Div {
    let palette = theme::palette();
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(theme::sized(theme::MODEL_ICON_TILE_PX)))
        .rounded(px(theme::RADIUS_MD_PX))
        .bg(rgb(palette.surface_raised))
        .child(icon_sized(glyph, IconSize::Card, palette.text))
}

fn account_card(cards: &ProviderCards, account: &ManagedRow, glyph: IconName) -> Div {
    let selector = managed_row_selector(&account.id);
    let palette = theme::palette();
    let find = |suffix: &str| {
        cards.rows.iter().find(|row| row.id.strip_suffix(suffix) == Some(account.id.as_str()))
    };
    let computer = find(MODEL_THIS_COMPUTER_SUFFIX);
    let machine = find(MODEL_VIRTUAL_MACHINE_SUFFIX);
    let title = section_title(account.title.clone()).truncate();
    let names = v_flex()
        .flex_1()
        .min_w_0()
        .child(explained_title(title, &selector, account.title.clone(), account.about))
        .children(account.hint.clone().map(|line| muted_text(line).truncate()));
    let head = layout::inline(layout::LOOSE)
        .py_2()
        .child(icon_tile(glyph))
        .child(names)
        .child(account_menu(cards, account, [computer, machine]));
    let key_line = detail_text(account);
    let second = if key_line.is_empty() {
        let here = format!("{}{MODEL_THIS_COMPUTER_SUFFIX}", account.id);
        let there = format!("{}{MODEL_VIRTUAL_MACHINE_SUFFIX}", account.id);
        let here_about = (
            copy::MODEL_THIS_COMPUTER.as_str(),
            IconName::MonitorSmartphone,
            &copy::ABOUT_ROW_MODEL_THIS_COMPUTER,
        );
        let there_about = (
            copy::MODEL_VIRTUAL_MACHINE.as_str(),
            IconName::Archive,
            &copy::ABOUT_ROW_MODEL_VIRTUAL_MACHINE,
        );
        layout::wrap(px(theme::SPACE_32_PX))
            .child(half(cards, &here, here_about, computer))
            .child(half(cards, &there, there_about, machine))
    } else {
        layout::inline(layout::NORMAL)
            .min_h(px(theme::sized(theme::BUTTON_H_PX)))
            .child(muted_text(key_line).min_w_0().truncate())
    };
    outlined_card()
        .px(px(theme::SPACE_12_PX))
        .bg(rgb(palette.panel_background))
        .child(head)
        .child(second.py_2().border_t_1().border_color(rgb(palette.border)))
        .debug_selector(move || selector.clone())
}

pub fn model_provider_head(cards: &ProviderCards) -> Div {
    let pending = cards.offers().filter(|row| signing(row)).map(|row| {
        layout::inline(layout::NORMAL)
            .child(section_title(row.title.clone()))
            .child(state(row))
            .children(row.actions.iter().map(|action| control(cards, row, action)))
    });
    let items: Vec<AnyElement> = cards
        .offers()
        .filter(|row| !signing(row))
        .flat_map(|row| {
            let note = Some(detail_text(row)).filter(|note| !note.is_empty());
            row.actions.iter().map(move |action| {
                let note = match action.command {
                    ManagedCommand::OpenLink(_) => None,
                    _ => note.clone().map(SharedString::from),
                };
                menu_entry(cards, row, action, note, row.about)
            })
        })
        .collect();
    let host = (SharedString::from(MODEL_ADD_ACCOUNT_ID), theme::GRAPH_MENU_WIDTH_PX);
    let add = dropdown(cards, MODEL_ADD_ACCOUNT_ID, host, Some(items), |click| {
        let label = copy::MODEL_ADD_ACCOUNT;
        let button = control_button(
            MODEL_ADD_ACCOUNT_ID,
            IconName::Plus,
            Some(label.into()),
            label.into(),
            click,
        );
        named(button, Role::Button, label)
            .border_1()
            .border_color(rgb(theme::palette().control_border))
    });
    layout::inline(layout::LOOSE).children(pending).child(add)
}

pub fn model_provider_cards(cards: &ProviderCards) -> Div {
    let accounts = cards.rows.iter().filter_map(|row| match row.card {
        Some(CardMark::Account(glyph)) => Some(account_card(cards, row, glyph)),
        _ => None,
    });
    let free = cards.rows.iter().find(|row| row.id == MODEL_CAPACITY_ID).map(|row| {
        let selector = managed_row_selector(&row.id);
        explained_title(muted_text(row.title.clone()), &selector, row.title.clone(), row.about)
    });
    layout::column(layout::LOOSE).children(accounts).children(free)
}
