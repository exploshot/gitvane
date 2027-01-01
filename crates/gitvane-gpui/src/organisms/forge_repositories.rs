use gpui::prelude::*;
use gpui::{AnyElement, Div, ScrollHandle, div, px};
use gpui_base::{h_flex, v_flex};
use shared_types::forge_repository::{ForgeRepository, ForgeVisibility};

use crate::atoms::{
    ActionHandler, BadgeTone, ButtonKind, TooltipExt, action_click, button, edit_action, meta_text,
    press, scrolled_rows, soft_badge, tab_reachable, text_action, text_input, toggle, virtual_list,
};
use crate::copy;
use crate::element_ids::{
    FORGE_CONNECT_ID, FORGE_EMPTY_SELECTOR, FORGE_FAILED_SELECTOR, FORGE_LIST_ID,
    FORGE_LOADING_SELECTOR, FORGE_MORE_ID, FORGE_RETRY_ID, FORGE_SEARCH_ID, forge_account_id,
    forge_owner_id, forge_row_clone_id, forge_row_id,
};
use crate::model::{ForgeAction, ForgeBrowser, ForgeListing};
use crate::molecules::{empty_state, filter_tabs};
use crate::organisms::skeleton_rows;
use crate::theme;

pub type ForgeHandler = ActionHandler<ForgeAction>;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ForgeRowMode<'a> {
    CloneEach { folder: &'a str },
    SelectMany,
}

fn visibility(row: &ForgeRepository) -> (&'static str, BadgeTone) {
    match row.visibility {
        ForgeVisibility::Public => (copy::FORGE_VISIBILITY_PUBLIC.as_str(), BadgeTone::Neutral),
        ForgeVisibility::Private => (copy::FORGE_VISIBILITY_PRIVATE.as_str(), BadgeTone::Warning),
        ForgeVisibility::Internal => (copy::FORGE_VISIBILITY_INTERNAL.as_str(), BadgeTone::Info),
    }
}

fn row_action(
    browser: &ForgeBrowser,
    index: usize,
    row: &ForgeRepository,
    mode: ForgeRowMode<'_>,
    on_action: &ForgeHandler,
) -> AnyElement {
    match mode {
        ForgeRowMode::CloneEach { folder } => tab_reachable(
            text_action(
                forge_row_clone_id(index),
                copy::COMMON_CLONE.as_str(),
                press(action_click(on_action, ForgeAction::CloneRow(index))),
            )
            .hint(copy::forge_clone_target(folder, &row.name)),
        )
        .into_any_element(),
        ForgeRowMode::SelectMany => tab_reachable(toggle(
            forge_row_clone_id(index),
            browser.is_selected(index),
            press(action_click(on_action, ForgeAction::Toggle(index))),
        ))
        .into_any_element(),
    }
}

fn repository_row(
    browser: &ForgeBrowser,
    index: usize,
    row: &ForgeRepository,
    mode: ForgeRowMode<'_>,
    on_action: &ForgeHandler,
) -> AnyElement {
    let (label, tone) = visibility(row);
    let pushed = row.pushed_at.as_deref().and_then(|at| at.get(..theme::FORGE_DATE_CHARACTERS));
    h_flex()
        .id(forge_row_id(index))
        .h(px(theme::sized(theme::ROW_H_PX)))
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
                .child(row_action(browser, index, row, mode, on_action)),
        )
        .into_any_element()
}

fn rows(
    browser: &ForgeBrowser,
    mode: ForgeRowMode<'_>,
    scroll: &ScrollHandle,
    on_action: &ForgeHandler,
) -> Div {
    let total = browser.rows().len() + usize::from(browser.has_more());
    let window = scrolled_rows(scroll, total, theme::sized(theme::ROW_H_PX));
    let shown = window
        .clone()
        .map(|index| match browser.rows().get(index) {
            Some(row) => repository_row(browser, index, row, mode, on_action),
            None => h_flex()
                .h(px(theme::sized(theme::ROW_H_PX)))
                .child(tab_reachable(text_action(
                    FORGE_MORE_ID,
                    copy::COMMON_LOAD_MORE,
                    press(action_click(on_action, ForgeAction::LoadMore)),
                )))
                .into_any_element(),
        })
        .collect();
    v_flex().h(px(theme::FORGE_LIST_HEIGHT_PX)).child(virtual_list(
        FORGE_LIST_ID,
        scroll,
        total,
        window,
        theme::sized(theme::ROW_H_PX),
        shown,
    ))
}

fn prompt(
    line: &'static str,
    selector: &'static str,
    id: &'static str,
    label: &'static str,
    action: ForgeAction,
    on_action: &ForgeHandler,
) -> Div {
    v_flex().items_center().gap_2().child(empty_state(line, None, selector)).child(tab_reachable(
        button(ButtonKind::Primary, id, label, press(action_click(on_action, action))),
    ))
}

fn without_rows(browser: &ForgeBrowser, on_action: &ForgeHandler) -> Div {
    match browser.listing() {
        ForgeListing::Loading => skeleton_rows(theme::PR_SKELETON_ROWS)
            .debug_selector(|| FORGE_LOADING_SELECTOR.to_owned()),
        ForgeListing::Failed => prompt(
            match browser.blocked() {
                Some(reason) => copy::credential_note(reason).as_str(),
                None => copy::FORGE_NOT_LOADED.as_str(),
            },
            FORGE_FAILED_SELECTOR,
            FORGE_RETRY_ID,
            copy::COMMON_RETRY.as_str(),
            ForgeAction::Retry,
            on_action,
        ),
        ForgeListing::Loaded if browser.accounts().is_empty() => prompt(
            copy::FORGE_NOT_CONNECTED.as_str(),
            FORGE_EMPTY_SELECTOR,
            FORGE_CONNECT_ID,
            copy::COMMON_CONNECT_ACCOUNT.as_str(),
            ForgeAction::Connect,
            on_action,
        ),
        ForgeListing::Loaded => empty_state(copy::FORGE_EMPTY, None, FORGE_EMPTY_SELECTOR),
    }
}

pub fn forge_repositories(
    browser: &ForgeBrowser,
    mode: ForgeRowMode<'_>,
    scroll: &ScrollHandle,
    on_action: &ForgeHandler,
) -> Div {
    if browser.accounts().is_empty() {
        return without_rows(browser, on_action);
    }
    let owners = browser.owners();
    let body = if browser.rows().is_empty() {
        without_rows(browser, on_action).h(px(theme::FORGE_LIST_HEIGHT_PX))
    } else {
        rows(browser, mode, scroll, on_action)
    };
    v_flex()
        .gap_2()
        .child(
            h_flex().gap_1().children(
                filter_tabs(
                    browser.accounts().iter().enumerate(),
                    |(index, _)| index == browser.account(),
                    forge_account_id,
                    |(_, account)| copy::forge_account_label(account.kind.label(), &account.login),
                    on_action,
                    |(index, _)| ForgeAction::SelectAccount(index),
                    &[],
                )
                .map(tab_reachable),
            ),
        )
        .child(
            text_input(
                FORGE_SEARCH_ID,
                &browser.search,
                copy::FORGE_SEARCH_PLACEHOLDER,
                edit_action(on_action, ForgeAction::Search),
            )
            .autofocus(true)
            .tab_navigates(),
        )
        .child(
            h_flex().flex_wrap().gap_1().children(
                filter_tabs(
                    std::iter::once(None).chain(owners.iter().map(|owner| Some(owner.as_str()))),
                    |owner| owner == browser.owner(),
                    forge_owner_id,
                    |owner| owner.map_or(copy::FORGE_OWNER_ALL.to_owned(), str::to_owned),
                    on_action,
                    |owner| ForgeAction::SelectOwner(owner.map(str::to_owned)),
                    &[],
                )
                .map(tab_reachable),
            ),
        )
        .child(body)
}
