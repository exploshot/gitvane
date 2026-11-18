use std::rc::Rc;

use gpui::prelude::*;
use gpui::{Div, div};

use super::menu_row::menu_row;
use super::popover::{DropdownAlign, dropdown_host};
use crate::atoms::{
    ActionHandler, ButtonKind, ClickHandler, IconName, IconSize, action_click, button,
    chevron_action, text_tooltip,
};
use crate::copy;
use crate::element_ids::{
    REPO_PR_ACTION_PREFIX, REPO_PR_MERGE_METHODS_ID, REPO_PR_MORE_ID, REPO_PR_OPEN_BROWSER_ID,
    REPO_PR_OPEN_REVIEW_ID, REPO_PR_VERDICT_PREFIX, choice_id, verdict_id,
};
use crate::model::{
    MERGE_METHODS, PullRequestBarAction, PullRequestBarView, PullRequestControl,
    PullRequestRowView, ReviewTarget, ReviewVerdict, control_block, merge_method_label,
    verdict_block,
};
use crate::theme;

pub struct VerdictControl {
    pub verdict: ReviewVerdict,
    pub blocked: Option<&'static str>,
}

pub fn review_actions(
    prefix: &'static str,
    controls: &[VerdictControl],
    on_pick: impl Fn(ReviewVerdict) -> ClickHandler,
) -> Div {
    div().flex().flex_wrap().gap_2().children(controls.iter().map(|control| {
        let id = verdict_id(prefix, control.verdict.slug());
        let selector = id.to_string();
        button(
            ButtonKind::Secondary,
            id,
            control.verdict.label(),
            control.blocked.is_none(),
            on_pick(control.verdict),
        )
        .debug_selector(move || selector.clone())
        .when_some(control.blocked, |button, reason| button.tooltip(text_tooltip(reason)))
    }))
}

fn copy_entries(row: &PullRequestRowView) -> Vec<(&'static str, String)> {
    [
        row.web_url.clone().map(|url| (copy::REPO_PR_COPY_LINK, url)),
        Some((copy::REPO_PR_COPY_REFERENCE, row.reference.clone())),
        row.head.as_ref().map(|head| (copy::REPO_PR_COPY_HEAD_BRANCH, head.branch.clone())),
    ]
    .into_iter()
    .flatten()
    .collect()
}

fn overflow_menu<A: Clone + 'static>(
    row: &PullRequestRowView,
    overflow_open: bool,
    wrap: fn(PullRequestBarAction) -> A,
    on_action: &ActionHandler<A>,
) -> Div {
    let panel = overflow_open.then(|| {
        div()
            .flex()
            .flex_col()
            .children(copy_entries(row).into_iter().enumerate().map(|(index, (label, text))| {
                menu_row(
                    choice_id(REPO_PR_MORE_ID, index),
                    label,
                    true,
                    false,
                    action_click(on_action, wrap(PullRequestBarAction::Copy(text))),
                )
            }))
            .into_any_element()
    });
    let dismiss = Rc::clone(on_action);
    let trigger = chevron_action(
        REPO_PR_MORE_ID,
        copy::REPO_PR_MORE,
        (IconName::ChevronDown, IconSize::Chip, false),
        true,
        action_click(on_action, wrap(PullRequestBarAction::SetOverflow(!overflow_open))),
    )
    .debug_selector(|| REPO_PR_MORE_ID.to_owned());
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
    blocked: Option<&'static str>,
    wrap: fn(PullRequestBarAction) -> A,
    on_action: &ActionHandler<A>,
) -> impl IntoElement {
    let id = verdict_id(REPO_PR_ACTION_PREFIX, control.slug());
    let selector = id.to_string();
    button(
        ButtonKind::Secondary,
        id,
        control.label(),
        blocked.is_none(),
        action_click(on_action, wrap(control.bar_action())),
    )
    .debug_selector(move || selector.clone())
    .when_some(blocked, |button, reason| button.tooltip(text_tooltip(reason)))
}

pub fn pull_request_action_bar<A: Clone + 'static>(
    row: &PullRequestRowView,
    view: &PullRequestBarView,
    wrap: fn(PullRequestBarAction) -> A,
    on_action: &ActionHandler<A>,
) -> Div {
    let target = ReviewTarget::from_row(row);
    let verdicts = ReviewVerdict::ALL.map(|verdict| VerdictControl {
        verdict,
        blocked: verdict_block(verdict, row.is_open(), None),
    });
    let merge_block = control_block(PullRequestControl::Merge, row, view);
    let mergeable = PullRequestControl::Merge.applies_to(row) && merge_block.is_none();
    let open_review_click =
        action_click(on_action, wrap(PullRequestBarAction::OpenReview(target.clone())));
    let open_review = (if mergeable {
        button(
            ButtonKind::Secondary,
            REPO_PR_OPEN_REVIEW_ID,
            copy::REPO_PR_OPEN_REVIEW,
            true,
            open_review_click,
        )
    } else {
        button(
            ButtonKind::Primary,
            REPO_PR_OPEN_REVIEW_ID,
            copy::REPO_PR_OPEN_REVIEW,
            true,
            open_review_click,
        )
    })
    .debug_selector(|| REPO_PR_OPEN_REVIEW_ID.to_owned());
    let merge = mergeable.then(|| {
        let id = verdict_id(REPO_PR_ACTION_PREFIX, PullRequestControl::Merge.slug());
        let selector = id.to_string();
        div()
            .flex()
            .items_center()
            .gap_1()
            .child(
                button(
                    ButtonKind::Primary,
                    id,
                    PullRequestControl::Merge.label(),
                    true,
                    action_click(on_action, wrap(PullRequestControl::Merge.bar_action())),
                )
                .debug_selector(move || selector.clone()),
            )
            .child(merge_methods_menu(view, wrap, on_action))
    });
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_2()
        .children(merge)
        .child(open_review)
        .children(
            PullRequestControl::ALL
                .into_iter()
                .filter(|control| control.applies_to(row))
                .filter(|control| !(mergeable && *control == PullRequestControl::Merge))
                .map(|control| {
                    control_button(control, control_block(control, row, view), wrap, on_action)
                }),
        )
        .child(
            button(
                ButtonKind::Secondary,
                REPO_PR_OPEN_BROWSER_ID,
                copy::REPO_PR_OPEN_BROWSER,
                true,
                action_click(on_action, wrap(PullRequestBarAction::OpenInBrowser(target.clone()))),
            )
            .debug_selector(|| REPO_PR_OPEN_BROWSER_ID.to_owned()),
        )
        .child(review_actions(REPO_PR_VERDICT_PREFIX, &verdicts, |verdict| {
            Box::new(action_click(
                on_action,
                wrap(PullRequestBarAction::OpenReview(target.clone().with_verdict(verdict))),
            ))
        }))
        .child(overflow_menu(row, view.overflow_open, wrap, on_action))
}
