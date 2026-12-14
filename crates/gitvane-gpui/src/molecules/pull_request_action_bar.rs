use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, Div, SharedString, div, px, rgb};

use super::menu_row::{menu_row, reason_menu_row};
use super::popover::{DropdownAlign, dropdown_host};
use super::split_button::split_button;
use crate::atoms::{
    ActionHandler, ButtonKind, IconButtonKind, IconName, TooltipExt, action_click, button, icon,
    icon_button, press, press_if, pressable,
};
use crate::copy;
use crate::element_ids::{
    REPO_PR_ACTION_PREFIX, REPO_PR_MERGE_METHODS_ID, REPO_PR_MORE_ID, REPO_PR_OPEN_REVIEW_ID,
    REPO_PR_VERDICT_MENU_SLUG, REPO_PR_VERDICT_PREFIX, choice_id, verdict_id,
};
use crate::model::{
    MERGE_METHODS, PullRequestBarAction, PullRequestBarView, PullRequestControl,
    PullRequestRowView, ReviewVerdict, admin_merge_label, control_block, verdict_control_block,
};
use crate::theme::{self, ThemeStyle};
use gpui_base::v_flex;

fn overflow_entries(
    row: &PullRequestRowView,
    view: &PullRequestBarView,
) -> Vec<(&'static str, PullRequestBarAction, Option<&'static str>)> {
    let copies = [
        row.web_url.clone().map(|url| (copy::REPO_PR_COPY_LINK, url)),
        Some((copy::REPO_PR_COPY_REFERENCE, row.reference.clone())),
    ]
    .into_iter()
    .flatten()
    .map(|(label, text)| (label, PullRequestBarAction::Copy(text), None));
    let branch = PullRequestControl::Checkout;
    let go_to_branch = row.head.as_ref().map(|_| {
        (copy::REPO_PR_GO_TO_BRANCH, branch.bar_action(), control_block(branch, row, view))
    });
    let take_offline = (!view.local_repository_open).then_some((
        copy::OFFLINE_TAKE_ACTION,
        PullRequestBarAction::TakeOffline,
        None,
    ));
    copies
        .chain([(copy::REPO_PR_OPEN_BROWSER, PullRequestBarAction::OpenInBrowser, None)])
        .chain(take_offline)
        .chain(go_to_branch)
        .collect()
}

fn overflow_menu<A: Clone + 'static>(
    row: &PullRequestRowView,
    view: &PullRequestBarView,
    wrap: fn(PullRequestBarAction) -> A,
    on_action: &ActionHandler<A>,
) -> Div {
    let panel = view.overflow_open.then(|| {
        v_flex()
            .children(overflow_entries(row, view).into_iter().enumerate().map(
                |(index, (label, action, blocked))| {
                    reason_menu_row(
                        choice_id(REPO_PR_MORE_ID, index),
                        label,
                        blocked.map(SharedString::from),
                        None,
                        false,
                        action_click(on_action, wrap(action)),
                    )
                },
            ))
            .into_any_element()
    });
    let dismiss = Rc::clone(on_action);
    let trigger = icon_button(
        REPO_PR_MORE_ID,
        IconName::Ellipsis,
        copy::REPO_PR_MORE,
        IconButtonKind::Compact,
        press(action_click(
            on_action,
            wrap(PullRequestBarAction::SetOverflow(!view.overflow_open)),
        )),
    );
    dropdown_host(
        REPO_PR_MORE_ID,
        trigger,
        panel,
        theme::MENU_WIDTH_PX,
        DropdownAlign::End,
        move |_, _, cx| dismiss(wrap(PullRequestBarAction::SetOverflow(false)), cx),
    )
}

fn review_menu<A: Clone + 'static>(
    row: &PullRequestRowView,
    view: &PullRequestBarView,
    wrap: fn(PullRequestBarAction) -> A,
    on_action: &ActionHandler<A>,
) -> Div {
    let control = PullRequestControl::Review;
    let blocked = control_block(control, row, view);
    let panel = view.verdict_menu_open.then(|| {
        v_flex()
            .children(ReviewVerdict::ALL.into_iter().map(|verdict| {
                reason_menu_row(
                    verdict_id(REPO_PR_VERDICT_PREFIX, verdict.slug()),
                    verdict.label(),
                    verdict_control_block(verdict, row, view).map(SharedString::from),
                    None,
                    false,
                    action_click(on_action, wrap(PullRequestBarAction::OpenVerdict(verdict))),
                )
            }))
            .into_any_element()
    });
    let dismiss = Rc::clone(on_action);
    let id = verdict_id(REPO_PR_ACTION_PREFIX, control.slug());
    let selector = id.to_string();
    let trigger = button(
        ButtonKind::Secondary,
        id,
        control.label(),
        press_if(
            blocked.is_none(),
            action_click(
                on_action,
                wrap(PullRequestBarAction::SetVerdictMenu(!view.verdict_menu_open)),
            ),
        ),
    )
    .debug_selector(move || selector.clone())
    .when_some(blocked, |button, reason| button.hint(reason));
    dropdown_host(
        verdict_id(REPO_PR_VERDICT_PREFIX, REPO_PR_VERDICT_MENU_SLUG),
        trigger,
        panel,
        theme::MENU_WIDTH_PX,
        DropdownAlign::Start,
        move |_, _, cx| dismiss(wrap(PullRequestBarAction::SetVerdictMenu(false)), cx),
    )
}

fn merge_methods_panel<A: Clone + 'static>(
    view: &PullRequestBarView,
    wrap: fn(PullRequestBarAction) -> A,
    on_action: &ActionHandler<A>,
) -> AnyElement {
    let admin_offset = MERGE_METHODS.len();
    v_flex()
        .children(
            MERGE_METHODS
                .into_iter()
                .enumerate()
                .filter(|(_, method)| view.selects_method() && view.allows(*method))
                .map(|(index, method)| {
                    menu_row(
                        choice_id(REPO_PR_MERGE_METHODS_ID, index),
                        view.menu_label(method),
                        false,
                        press(action_click(on_action, wrap(PullRequestBarAction::Merge(method)))),
                    )
                }),
        )
        .children(
            MERGE_METHODS
                .into_iter()
                .enumerate()
                .filter(|(_, method)| view.accepts_admin(*method))
                .map(|(index, method)| {
                    menu_row(
                        choice_id(REPO_PR_MERGE_METHODS_ID, admin_offset + index),
                        admin_merge_label(method),
                        false,
                        press(action_click(
                            on_action,
                            wrap(PullRequestBarAction::AdminMerge(method)),
                        )),
                    )
                }),
        )
        .into_any_element()
}

pub fn control_button<A: Clone + 'static>(
    control: PullRequestControl,
    kind: ButtonKind,
    blocked: Option<&'static str>,
    wrap: fn(PullRequestBarAction) -> A,
    on_action: &ActionHandler<A>,
) -> impl IntoElement {
    let id = verdict_id(REPO_PR_ACTION_PREFIX, control.slug());
    let selector = id.to_string();
    button(
        kind,
        id,
        control.label(),
        press_if(blocked.is_none(), action_click(on_action, wrap(control.bar_action()))),
    )
    .debug_selector(move || selector.clone())
    .when_some(blocked, |button, reason| button.hint(reason))
}

fn merge_split<A: Clone + 'static>(
    view: &PullRequestBarView,
    wrap: fn(PullRequestBarAction) -> A,
    on_action: &ActionHandler<A>,
) -> Div {
    let palette = theme::palette();
    let id = verdict_id(REPO_PR_ACTION_PREFIX, PullRequestControl::Merge.slug());
    let selector = id.to_string();
    let primary = pressable(
        div()
            .flex()
            .items_center()
            .h(px(theme::CONTROL_H_PX))
            .px(px(theme::SPACE_12_PX))
            .bg(palette.accent_bg.rgba())
            .type_primary()
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .text_color(rgb(palette.accent))
            .child(view.merge_label(view.merge_method)),
        id,
        press(action_click(on_action, wrap(view.primary_action()))),
    )
    .debug_selector(move || selector.clone());
    let method_rows = if view.selects_method() {
        view.allowed.into_iter().filter(|allowed| *allowed).count()
    } else {
        0
    };
    let admin_rows = if view.admin_direct {
        view.allowed.into_iter().filter(|allowed| *allowed).count()
    } else {
        0
    };
    let primary_rows = usize::from(
        view.selects_method() || view.mode == shared_types::provider::ProviderMergeMode::Blocked,
    );
    if method_rows + admin_rows <= primary_rows {
        return div().flex_shrink_0().child(primary);
    }
    let chevron = pressable(
        div()
            .flex()
            .items_center()
            .justify_center()
            .w(px(theme::SPLIT_CHEVRON_WIDTH_PX))
            .h(px(theme::CONTROL_H_PX))
            .bg(palette.accent_bg.rgba())
            .child(icon(IconName::ChevronDown, palette.accent)),
        REPO_PR_MERGE_METHODS_ID,
        press(action_click(
            on_action,
            wrap(PullRequestBarAction::SetMergeMenu(!view.merge_menu_open)),
        )),
    )
    .debug_selector(|| REPO_PR_MERGE_METHODS_ID.to_owned())
    .hint(copy::PR_ACTION_MERGE_METHODS);
    let panel = view.merge_menu_open.then(|| merge_methods_panel(view, wrap, on_action));
    let dismiss = Rc::clone(on_action);
    dropdown_host(
        REPO_PR_MERGE_METHODS_ID,
        split_button(primary, chevron),
        panel,
        theme::MENU_WIDTH_PX,
        DropdownAlign::Start,
        move |_, _, cx| dismiss(wrap(PullRequestBarAction::SetMergeMenu(false)), cx),
    )
    .flex_shrink_0()
}

pub fn pull_request_action_bar<A: Clone + 'static>(
    row: &PullRequestRowView,
    view: &PullRequestBarView,
    wrap: fn(PullRequestBarAction) -> A,
    on_action: &ActionHandler<A>,
) -> Div {
    use PullRequestControl::{Checkout, Close, MarkReady, Merge, Reopen};
    let blocked = |control| control_block(control, row, view);
    let merge_block = blocked(Merge);
    let primary = match [MarkReady, Reopen].into_iter().find(|control| control.applies_to(row)) {
        Some(control) => Some(
            control_button(control, ButtonKind::Primary, blocked(control), wrap, on_action)
                .into_any_element(),
        ),
        None if Merge.applies_to(row) && merge_block.is_none() => {
            Some(merge_split(view, wrap, on_action).into_any_element())
        }
        None if Merge.applies_to(row) => Some(
            control_button(Merge, ButtonKind::Secondary, merge_block, wrap, on_action)
                .into_any_element(),
        ),
        None => None,
    };
    let review_kind =
        if Merge.applies_to(row) && merge_block.is_some() && !MarkReady.applies_to(row) {
            ButtonKind::Primary
        } else {
            ButtonKind::Secondary
        };
    let open_review = button(
        review_kind,
        REPO_PR_OPEN_REVIEW_ID,
        copy::REPO_PR_OPEN_REVIEW,
        press(action_click(on_action, wrap(PullRequestBarAction::OpenReview))),
    )
    .debug_selector(|| REPO_PR_OPEN_REVIEW_ID.to_owned());
    div()
        .flex()
        .items_center()
        .gap_2()
        .children(primary)
        .children((!view.review_open).then_some(open_review))
        .children(
            (PullRequestControl::Review.applies_to(row) && !view.review_open)
                .then(|| review_menu(row, view, wrap, on_action)),
        )
        .children(Checkout.applies_to(row).then(|| {
            control_button(Checkout, ButtonKind::Secondary, blocked(Checkout), wrap, on_action)
        }))
        .children(
            Close
                .applies_to(row)
                .then(|| control_button(Close, ButtonKind::Ghost, blocked(Close), wrap, on_action)),
        )
        .child(overflow_menu(row, view, wrap, on_action))
}
