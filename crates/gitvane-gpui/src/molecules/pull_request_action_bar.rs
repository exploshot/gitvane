use std::rc::Rc;

use gpui::prelude::*;
use gpui::{Div, SharedString, div};

use super::menu_row::{menu_row, reason_menu_row};
use super::popover::{DropdownAlign, dropdown_host};
use crate::atoms::{
    ActionHandler, ButtonKind, IconButtonKind, IconName, IconSize, TooltipExt, action_click,
    button, chevron_action, icon_button,
};
use crate::copy;
use crate::element_ids::{
    REPO_PR_ACTION_PREFIX, REPO_PR_MERGE_METHODS_ID, REPO_PR_MORE_ID, REPO_PR_OPEN_REVIEW_ID,
    choice_id, verdict_id,
};
use crate::model::{
    MERGE_METHODS, PullRequestBarAction, PullRequestBarView, PullRequestControl,
    PullRequestRowView, ReviewTarget, control_block, merge_method_label,
};
use crate::theme;

fn overflow_entries(
    row: &PullRequestRowView,
    view: &PullRequestBarView,
) -> Vec<(&'static str, PullRequestBarAction, Option<&'static str>)> {
    let target = ReviewTarget::from_row(row);
    let rerun = PullRequestControl::RerunChecks;
    let copies = [
        row.web_url.clone().map(|url| (copy::REPO_PR_COPY_LINK, url)),
        Some((copy::REPO_PR_COPY_REFERENCE, row.reference.clone())),
        row.head.as_ref().map(|head| (copy::REPO_PR_COPY_HEAD_BRANCH, head.branch.clone())),
    ]
    .into_iter()
    .flatten()
    .map(|(label, text)| (label, PullRequestBarAction::Copy(text), None));
    copies
        .chain([(copy::REPO_PR_OPEN_BROWSER, PullRequestBarAction::OpenInBrowser(target), None)])
        .chain(
            rerun
                .applies_to(row)
                .then(|| (rerun.label(), rerun.bar_action(), control_block(rerun, row, view))),
        )
        .collect()
}

fn overflow_menu<A: Clone + 'static>(
    row: &PullRequestRowView,
    view: &PullRequestBarView,
    wrap: fn(PullRequestBarAction) -> A,
    on_action: &ActionHandler<A>,
) -> Div {
    let panel = view.overflow_open.then(|| {
        div()
            .flex()
            .flex_col()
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
        IconButtonKind::Compact { enabled: true },
        action_click(on_action, wrap(PullRequestBarAction::SetOverflow(!view.overflow_open))),
    );
    dropdown_host(trigger, panel, theme::MENU_WIDTH_PX, DropdownAlign::End, move |_, _, cx| {
        dismiss(wrap(PullRequestBarAction::SetOverflow(false)), cx)
    })
}

fn merge_methods_menu<A: Clone + 'static>(
    view: &PullRequestBarView,
    wrap: fn(PullRequestBarAction) -> A,
    on_action: &ActionHandler<A>,
) -> Div {
    let panel = view.merge_menu_open.then(|| {
        div()
            .flex()
            .flex_col()
            .children(MERGE_METHODS.into_iter().enumerate().map(|(index, method)| {
                menu_row(
                    choice_id(REPO_PR_MERGE_METHODS_ID, index),
                    merge_method_label(method),
                    true,
                    false,
                    action_click(on_action, wrap(PullRequestBarAction::Merge(method))),
                )
            }))
            .into_any_element()
    });
    let dismiss = Rc::clone(on_action);
    let trigger = chevron_action(
        REPO_PR_MERGE_METHODS_ID,
        copy::PR_ACTION_MERGE_METHODS,
        (IconName::ChevronDown, IconSize::Chip, false),
        true,
        action_click(on_action, wrap(PullRequestBarAction::SetMergeMenu(!view.merge_menu_open))),
    )
    .debug_selector(|| REPO_PR_MERGE_METHODS_ID.to_owned());
    dropdown_host(trigger, panel, theme::MENU_WIDTH_PX, DropdownAlign::End, move |_, _, cx| {
        dismiss(wrap(PullRequestBarAction::SetMergeMenu(false)), cx)
    })
}

fn control_button<A: Clone + 'static>(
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
        blocked.is_none(),
        action_click(on_action, wrap(control.bar_action())),
    )
    .debug_selector(move || selector.clone())
    .when_some(blocked, |button, reason| button.hint(reason))
}

fn merge_split<A: Clone + 'static>(
    view: &PullRequestBarView,
    wrap: fn(PullRequestBarAction) -> A,
    on_action: &ActionHandler<A>,
) -> Div {
    div()
        .flex()
        .items_center()
        .gap_1()
        .child(control_button(
            PullRequestControl::Merge,
            ButtonKind::Primary,
            None,
            wrap,
            on_action,
        ))
        .child(merge_methods_menu(view, wrap, on_action))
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
    let primary = if MarkReady.applies_to(row) {
        Some(
            control_button(MarkReady, ButtonKind::Primary, blocked(MarkReady), wrap, on_action)
                .into_any_element(),
        )
    } else if Reopen.applies_to(row) {
        Some(
            control_button(Reopen, ButtonKind::Primary, blocked(Reopen), wrap, on_action)
                .into_any_element(),
        )
    } else if Merge.applies_to(row) && merge_block.is_none() {
        Some(merge_split(view, wrap, on_action).into_any_element())
    } else if Merge.applies_to(row) {
        Some(
            control_button(Merge, ButtonKind::Secondary, merge_block, wrap, on_action)
                .into_any_element(),
        )
    } else {
        None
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
        true,
        action_click(
            on_action,
            wrap(PullRequestBarAction::OpenReview(ReviewTarget::from_row(row))),
        ),
    )
    .debug_selector(|| REPO_PR_OPEN_REVIEW_ID.to_owned());
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_2()
        .children(primary)
        .child(open_review)
        .child(control_button(Checkout, ButtonKind::Secondary, blocked(Checkout), wrap, on_action))
        .children(
            Close
                .applies_to(row)
                .then(|| control_button(Close, ButtonKind::Ghost, blocked(Close), wrap, on_action)),
        )
        .child(overflow_menu(row, view, wrap, on_action))
}
