use gpui::prelude::*;
use gpui::{AnyElement, Div, ScrollHandle, div, px};
use gpui_base::{h_flex, v_flex};
use shared_types::forge_repository::{ForgeRepository, ForgeVisibility};

use crate::atoms::{
    ActionHandler, BadgeTone, ButtonKind, action_click, button, edit_action, meta_text, press,
    scrolled_rows, soft_badge, text_action, text_input, toggle, virtual_list,
};
use crate::copy;
use crate::element_ids::{
    FORGE_CONNECT_ID, FORGE_EMPTY_SELECTOR, FORGE_FAILED_SELECTOR, FORGE_LIST_ID,
    FORGE_LOADING_SELECTOR, FORGE_MORE_ID, FORGE_RETRY_ID, FORGE_SEARCH_ID, forge_account_id,
    forge_owner_id, forge_row_clone_id, forge_row_id,
};
use crate::model::{ForgeAction, ForgeBrowser};
use crate::molecules::{empty_state, filter_tabs};
use crate::organisms::pull_request_states::skeleton_rows;
use crate::theme;

pub type ForgeHandler = ActionHandler<ForgeAction>;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ForgeRowMode {
    CloneEach,
    SelectMany,
    Connected,
}

fn visibility(row: &ForgeRepository) -> (&'static str, BadgeTone) {
    match row.visibility {
        ForgeVisibility::Public => (copy::FORGE_VISIBILITY_PUBLIC, BadgeTone::Neutral),
        ForgeVisibility::Private => (copy::FORGE_VISIBILITY_PRIVATE, BadgeTone::Warning),
        ForgeVisibility::Internal => (copy::FORGE_VISIBILITY_INTERNAL, BadgeTone::Info),
    }
}

fn row_action(
    browser: &ForgeBrowser,
    index: usize,
    mode: ForgeRowMode,
    on_action: &ForgeHandler,
) -> AnyElement {
    match mode {
        ForgeRowMode::CloneEach => text_action(
            forge_row_clone_id(index),
            copy::FORGE_CLONE,
            press(action_click(on_action, ForgeAction::CloneRow(index))),
        )
        .into_any_element(),
        ForgeRowMode::SelectMany => toggle(
            forge_row_clone_id(index),
            browser.is_selected(index),
            press(action_click(on_action, ForgeAction::Toggle(index))),
        )
        .into_any_element(),
        ForgeRowMode::Connected => div().into_any_element(),
    }
}

fn repository_row(
    browser: &ForgeBrowser,
    index: usize,
    row: &ForgeRepository,
    mode: ForgeRowMode,
    on_action: &ForgeHandler,
) -> AnyElement {
    let (label, tone) = visibility(row);
    let pushed = row.pushed_at.as_deref().and_then(|at| at.get(..theme::FORGE_DATE_CHARACTERS));
    h_flex()
        .id(forge_row_id(index))
        .h(px(theme::ROW_H_PX))
        .items_center()
        .gap_2()
        .child(div().flex_1().min_w_0().truncate().child(row.full_path.clone()))
        .children(
            row.cloned_at.is_some().then(|| soft_badge(copy::FORGE_CLONED, BadgeTone::Success)),
        )
        .child(soft_badge(label, tone))
        .child(
            div()
                .w(px(theme::FORGE_ROW_STARS_WIDTH_PX))
                .child(meta_text(copy::forge_stars(row.stars))),
        )
        .child(
            div()
                .w(px(theme::FORGE_ROW_DATE_WIDTH_PX))
                .children(pushed.map(|date| meta_text(date.to_owned()))),
        )
        .child(
            div()
                .w(px(theme::FORGE_ROW_ACTION_WIDTH_PX))
                .child(row_action(browser, index, mode, on_action)),
        )
        .into_any_element()
}

fn rows(
    browser: &ForgeBrowser,
    mode: ForgeRowMode,
    scroll: &ScrollHandle,
    on_action: &ForgeHandler,
) -> Div {
    let total = browser.rows().len() + usize::from(browser.has_more());
    let window = scrolled_rows(scroll, total, theme::ROW_H_PX);
    let shown = window
        .clone()
        .map(|index| match browser.rows().get(index) {
            Some(row) => repository_row(browser, index, row, mode, on_action),
            None => h_flex()
                .h(px(theme::ROW_H_PX))
                .child(text_action(
                    FORGE_MORE_ID,
                    copy::FORGE_LOAD_MORE,
                    press(action_click(on_action, ForgeAction::LoadMore)),
                ))
                .into_any_element(),
        })
        .collect();
    v_flex().h(px(theme::FORGE_LIST_HEIGHT_PX)).child(virtual_list(
        FORGE_LIST_ID,
        scroll,
        total,
        window,
        theme::ROW_H_PX,
        shown,
    ))
}

fn not_connected(on_action: &ForgeHandler) -> Div {
    v_flex()
        .items_center()
        .gap_2()
        .child(empty_state(copy::FORGE_NOT_CONNECTED, None, FORGE_EMPTY_SELECTOR))
        .child(button(
            ButtonKind::Primary,
            FORGE_CONNECT_ID,
            copy::FORGE_CONNECT,
            press(action_click(on_action, ForgeAction::Connect)),
        ))
}

pub fn forge_repositories(
    browser: &ForgeBrowser,
    mode: ForgeRowMode,
    scroll: &ScrollHandle,
    on_action: &ForgeHandler,
) -> Div {
    if browser.accounts().is_empty() {
        return not_connected(on_action);
    }
    if mode == ForgeRowMode::Connected {
        return v_flex().gap_1().children(browser.accounts().iter().map(|account| {
            meta_text(copy::forge_account_label(account.kind.label(), &account.login))
        }));
    }
    let owners = browser.owners();
    let unlisted = browser.rows().is_empty();
    let body = if unlisted && browser.loading() {
        skeleton_rows(theme::PR_SKELETON_ROWS).debug_selector(|| FORGE_LOADING_SELECTOR.to_owned())
    } else if unlisted && browser.failed() {
        v_flex().child(empty_state(copy::FORGE_LIST_FAILED, None, FORGE_FAILED_SELECTOR)).child(
            button(
                ButtonKind::Secondary,
                FORGE_RETRY_ID,
                copy::RETRY,
                press(action_click(on_action, ForgeAction::Retry)),
            ),
        )
    } else if unlisted && browser.loaded() {
        empty_state(copy::FORGE_EMPTY, None, FORGE_EMPTY_SELECTOR)
    } else {
        rows(browser, mode, scroll, on_action)
    };
    v_flex()
        .gap_2()
        .child(h_flex().gap_1().children(filter_tabs(
            browser.accounts().iter().enumerate(),
            |(index, _)| index == browser.account(),
            forge_account_id,
            |(_, account)| copy::forge_account_label(account.kind.label(), &account.login),
            on_action,
            |(index, _)| ForgeAction::SelectAccount(index),
            &[],
        )))
        .child(
            text_input(
                FORGE_SEARCH_ID,
                browser.search(),
                copy::FORGE_SEARCH_PLACEHOLDER,
                edit_action(on_action, ForgeAction::Search),
            )
            .autofocus(true),
        )
        .child(h_flex().flex_wrap().gap_1().children(filter_tabs(
            std::iter::once(None).chain(owners.iter().map(|owner| Some(owner.as_str()))),
            |owner| owner == browser.owner(),
            forge_owner_id,
            |owner| owner.map_or(copy::FORGE_OWNER_ALL.to_owned(), str::to_owned),
            on_action,
            |owner| ForgeAction::SelectOwner(owner.map(str::to_owned)),
            &[],
        )))
        .child(body)
}
