use gpui::prelude::*;
use gpui::{AnyElement, Div, Stateful, div, px, rgb};

use crate::atoms::{
    BadgeTone, ButtonKind, IconName, action_click, badge, button, count_badge, icon_badge,
    meta_text, pressable, section_title,
};
use crate::copy;
use crate::element_ids::{
    REVIEW_CHECKS_EMPTY_SELECTOR, REVIEW_PENDING_EMPTY_SELECTOR, REVIEW_SIDE_BODY_ID,
    REVIEW_SIDE_SELECTOR, REVIEW_SIDE_TAB_CHECKS_ID, REVIEW_SIDE_TAB_OVERVIEW_ID,
    REVIEW_SIDE_TAB_PENDING_ID, REVIEW_SIDE_TAB_THREADS_ID, REVIEW_THREADS_EMPTY_SELECTOR,
    review_check_id, review_pending_delete_id, review_pending_edit_id, review_pending_recovery_id,
    review_thread_id,
};
use crate::model::{
    DraftPhase, DraftRecovery, DraftRecoveryAction, PendingControls, PendingRow, ReviewCheck,
    ReviewCheckState, ReviewSideTab, ReviewThread, ReviewThreadState,
};
use crate::molecules::{CentreTabView, centre_bar, centre_tab, empty_state};
use crate::organisms::provider_review::{ReviewAction, ReviewHandler};
use crate::theme;

const RESOLVED_COMMENT_LIMIT: usize = 1;

pub struct ReviewSide<'a> {
    pub tab: ReviewSideTab,
    pub threads: &'a [ReviewThread],
    pub comments_unavailable: bool,
    pub checks: &'a [ReviewCheck],
    pub checks_unavailable: bool,
    pub pending: &'a [PendingRow],
    pub pending_phase: DraftPhase,
    pub pending_controls: PendingControls,
}

fn tab_view(tab: ReviewSideTab, props: &ReviewSide<'_>) -> CentreTabView {
    let (id, label, count) = match tab {
        ReviewSideTab::Overview => (REVIEW_SIDE_TAB_OVERVIEW_ID, copy::REVIEW_SIDE_OVERVIEW, None),
        ReviewSideTab::Threads => {
            (REVIEW_SIDE_TAB_THREADS_ID, copy::REVIEW_SIDE_TAB_THREADS, Some(props.threads.len()))
        }
        ReviewSideTab::Checks => {
            (REVIEW_SIDE_TAB_CHECKS_ID, copy::REVIEW_SIDE_TAB_CHECKS, Some(props.checks.len()))
        }
        ReviewSideTab::Pending => {
            (REVIEW_SIDE_TAB_PENDING_ID, copy::REVIEW_SIDE_TAB_PENDING, Some(props.pending.len()))
        }
    };
    CentreTabView { id, label, count, selected: props.tab == tab }
}

fn tab_bar(props: &ReviewSide<'_>, on_action: &ReviewHandler) -> Div {
    let tabs = ReviewSideTab::ORDERED
        .iter()
        .map(|tab| {
            centre_tab(
                &tab_view(*tab, props),
                action_click(on_action, ReviewAction::SelectSideTab(*tab)),
            )
            .into_any_element()
        })
        .collect();
    centre_bar(tabs, Vec::new())
}

fn thread_group_title(state: ReviewThreadState) -> &'static str {
    match state {
        ReviewThreadState::Unresolved => copy::REVIEW_THREADS_UNRESOLVED,
        ReviewThreadState::Resolved => copy::REVIEW_THREADS_RESOLVED,
        ReviewThreadState::Outdated => copy::REVIEW_THREADS_OUTDATED,
    }
}

fn group_header(title: &'static str, count: usize) -> Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(section_title(title))
        .child(count_badge(count.to_string()))
}

fn thread_comment(comment: &crate::model::ReviewThreadComment) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .flex()
                .gap_2()
                .child(div().font_weight(gpui::FontWeight::SEMIBOLD).child(comment.author.clone()))
                .child(meta_text(comment.created_at.clone())),
        )
        .child(div().text_sm().child(comment.body.clone()))
}

fn thread_location(index: usize, thread: &ReviewThread, on_action: &ReviewHandler) -> AnyElement {
    let revealable = thread.path.is_some();
    let row = div().flex().items_center().gap_2().child(icon_badge(
        IconName::MessageSquare,
        thread.location.clone(),
        BadgeTone::Neutral,
    ));
    pressable(
        row,
        review_thread_id(index),
        revealable,
        action_click(on_action, ReviewAction::RevealThread(index)),
    )
    .into_any_element()
}

fn thread_card(index: usize, thread: &ReviewThread, on_action: &ReviewHandler) -> Div {
    let palette = theme::palette();
    let shown = match thread.state {
        ReviewThreadState::Resolved => RESOLVED_COMMENT_LIMIT,
        _ => thread.comments.len(),
    };
    let hidden = thread.comments.len().saturating_sub(shown);
    div()
        .flex()
        .flex_col()
        .gap_2()
        .p_2()
        .min_h(px(theme::REVIEW_THREAD_MIN_HEIGHT_PX))
        .border_1()
        .border_color(rgb(palette.border))
        .rounded(px(theme::SURFACE_RADIUS_PX))
        .child(thread_location(index, thread, on_action))
        .children(thread.comments.iter().take(shown).map(thread_comment))
        .children((hidden > 0).then(|| meta_text(copy::review_thread_hidden_replies(hidden))))
}

fn outdated_line(index: usize, thread: &ReviewThread, on_action: &ReviewHandler) -> AnyElement {
    let author = thread.comments.first().map(|comment| comment.author.clone());
    let row = div()
        .flex()
        .items_center()
        .gap_2()
        .overflow_hidden()
        .child(div().truncate().child(thread.location.clone()))
        .children(author.map(meta_text));
    pressable(
        row,
        review_thread_id(index),
        thread.path.is_some(),
        action_click(on_action, ReviewAction::RevealThread(index)),
    )
    .into_any_element()
}

fn threads_body(props: &ReviewSide<'_>, on_action: &ReviewHandler) -> Div {
    let body = div().flex().flex_col().gap_3().p_3();
    if props.threads.is_empty() {
        let line = if props.comments_unavailable {
            copy::REVIEW_THREADS_UNAVAILABLE
        } else {
            copy::REVIEW_THREADS_EMPTY
        };
        return body.child(empty_state(line, None, REVIEW_THREADS_EMPTY_SELECTOR));
    }
    ReviewThreadState::ORDERED.iter().fold(body, |body, state| {
        let members: Vec<(usize, &ReviewThread)> =
            props.threads.iter().enumerate().filter(|(_, thread)| thread.state == *state).collect();
        if members.is_empty() {
            return body;
        }
        let rows = members.iter().map(|(index, thread)| match state {
            ReviewThreadState::Outdated => outdated_line(*index, thread, on_action),
            _ => thread_card(*index, thread, on_action).into_any_element(),
        });
        body.child(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(group_header(thread_group_title(*state), members.len()))
                .children(rows),
        )
    })
}

fn check_badge(state: ReviewCheckState) -> Div {
    match state {
        ReviewCheckState::Failed => {
            icon_badge(IconName::CircleX, copy::REVIEW_CHECK_FAILED, BadgeTone::Danger)
        }
        ReviewCheckState::Running => {
            icon_badge(IconName::Loader, copy::REVIEW_CHECK_RUNNING, BadgeTone::Info)
        }
        ReviewCheckState::Passed => {
            icon_badge(IconName::CircleCheck, copy::REVIEW_CHECK_PASSED, BadgeTone::Success)
        }
        ReviewCheckState::Skipped => {
            icon_badge(IconName::Minus, copy::REVIEW_CHECK_NEUTRAL, BadgeTone::Neutral)
        }
    }
}

fn check_title(state: ReviewCheckState) -> &'static str {
    match state {
        ReviewCheckState::Failed => copy::REVIEW_CHECK_FAILED,
        ReviewCheckState::Running => copy::REVIEW_CHECK_RUNNING,
        ReviewCheckState::Passed => copy::REVIEW_CHECK_PASSED,
        ReviewCheckState::Skipped => copy::REVIEW_CHECK_NEUTRAL,
    }
}

fn check_row(index: usize, check: &ReviewCheck, on_action: &ReviewHandler) -> AnyElement {
    let row = div()
        .flex()
        .items_center()
        .gap_2()
        .child(check_badge(check.state))
        .child(div().flex_1().min_w_0().truncate().child(check.name.clone()))
        .children(check.workflow.clone().map(meta_text));
    pressable(
        row,
        review_check_id(index),
        check.url.is_some(),
        action_click(on_action, ReviewAction::OpenCheck(index)),
    )
    .into_any_element()
}

fn checks_body(props: &ReviewSide<'_>, on_action: &ReviewHandler) -> Div {
    let body = div().flex().flex_col().gap_3().p_3();
    if props.checks.is_empty() {
        let line = if props.checks_unavailable {
            copy::REVIEW_CHECKS_UNAVAILABLE
        } else {
            copy::REVIEW_CHECKS_EMPTY
        };
        return body.child(empty_state(line, None, REVIEW_CHECKS_EMPTY_SELECTOR));
    }
    ReviewCheckState::ORDERED.iter().fold(body, |body, state| {
        let members: Vec<(usize, &ReviewCheck)> =
            props.checks.iter().enumerate().filter(|(_, check)| check.state == *state).collect();
        if members.is_empty() {
            return body;
        }
        body.child(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(group_header(check_title(*state), members.len()))
                .children(members.iter().map(|(index, check)| check_row(*index, check, on_action))),
        )
    })
}

fn pending_card(index: usize, row: &PendingRow, enabled: bool, on_action: &ReviewHandler) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .p_2()
        .border_1()
        .border_color(rgb(theme::palette().border))
        .rounded(px(theme::SURFACE_RADIUS_PX))
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(div().flex_1().min_w_0().truncate().child(row.location.clone()))
                .children(row.stale.then(|| badge(copy::REVIEW_PENDING_STALE, BadgeTone::Warning))),
        )
        .child(div().text_sm().child(row.body.clone()))
        .child(
            div()
                .flex()
                .gap_2()
                .child(button(
                    ButtonKind::Secondary,
                    review_pending_edit_id(index),
                    copy::REVIEW_PENDING_EDIT,
                    enabled,
                    action_click(on_action, ReviewAction::EditDraftComment(index)),
                ))
                .child(button(
                    ButtonKind::Danger,
                    review_pending_delete_id(index),
                    copy::REVIEW_PENDING_DELETE,
                    enabled,
                    action_click(on_action, ReviewAction::DeleteDraftComment(index)),
                )),
        )
}

fn recovery_button(
    index: usize,
    action: DraftRecoveryAction,
    controls: &PendingControls,
    on_action: &ReviewHandler,
) -> Stateful<Div> {
    let (kind, label) = match action {
        DraftRecoveryAction::Reconcile => (ButtonKind::Secondary, copy::REVIEW_PENDING_RECONCILE),
        DraftRecoveryAction::Confirm => (ButtonKind::Secondary, copy::REVIEW_PENDING_CONFIRM),
        DraftRecoveryAction::Reopen => (ButtonKind::Secondary, copy::REVIEW_PENDING_REOPEN),
        DraftRecoveryAction::Discard if controls.discard_armed => {
            (ButtonKind::Danger, copy::REVIEW_PENDING_DISCARD_CONFIRM)
        }
        DraftRecoveryAction::Discard => (ButtonKind::Danger, copy::REVIEW_PENDING_DISCARD),
    };
    button(
        kind,
        review_pending_recovery_id(index),
        label,
        !controls.busy,
        action_click(on_action, ReviewAction::RecoverDraft(action)),
    )
}

fn recovery_panel(controls: &PendingControls, on_action: &ReviewHandler) -> Option<Div> {
    let (notice, actions): (&str, &[DraftRecoveryAction]) = match controls.recovery? {
        DraftRecovery::Unconfirmed => (
            copy::REVIEW_PENDING_UNCONFIRMED,
            &[
                DraftRecoveryAction::Reconcile,
                DraftRecoveryAction::Confirm,
                DraftRecoveryAction::Reopen,
                DraftRecoveryAction::Discard,
            ],
        ),
        DraftRecovery::Interrupted => (
            copy::REVIEW_PENDING_INTERRUPTED,
            &[DraftRecoveryAction::Reconcile, DraftRecoveryAction::Discard],
        ),
        DraftRecovery::HeadMoved => {
            (copy::REVIEW_PENDING_HEAD_MOVED, &[DraftRecoveryAction::Discard])
        }
    };
    Some(
        div().flex().flex_col().gap_2().child(div().text_sm().child(notice)).child(
            div().flex().flex_wrap().gap_2().children(
                actions
                    .iter()
                    .enumerate()
                    .map(|(index, action)| recovery_button(index, *action, controls, on_action)),
            ),
        ),
    )
}

fn pending_body(props: &ReviewSide<'_>, on_action: &ReviewHandler) -> Div {
    let body = div().flex().flex_col().gap_3().p_3();
    let line = match props.pending_phase {
        DraftPhase::Loading => {
            return super::provider_review::skeleton_column(theme::REVIEW_SKELETON_SIDE_LINES);
        }
        DraftPhase::Unlinked => copy::REVIEW_PENDING_UNLINKED,
        DraftPhase::Failed => copy::REVIEW_PENDING_FAILED,
        DraftPhase::Ready
            if props.pending.is_empty() && props.pending_controls.recovery.is_none() =>
        {
            copy::REVIEW_PENDING_EMPTY
        }
        DraftPhase::Ready => {
            let enabled = !props.pending_controls.busy && props.pending_controls.recovery.is_none();
            return body.children(recovery_panel(&props.pending_controls, on_action)).children(
                props
                    .pending
                    .iter()
                    .enumerate()
                    .map(|(index, row)| pending_card(index, row, enabled, on_action)),
            );
        }
    };
    body.child(empty_state(line, None, REVIEW_PENDING_EMPTY_SELECTOR))
}

pub fn review_side_pane(
    width: f32,
    props: &ReviewSide<'_>,
    overview: Div,
    on_action: &ReviewHandler,
) -> Div {
    let content = match props.tab {
        ReviewSideTab::Overview => overview,
        ReviewSideTab::Threads => threads_body(props, on_action),
        ReviewSideTab::Checks => checks_body(props, on_action),
        ReviewSideTab::Pending => pending_body(props, on_action),
    };
    super::provider_review::pane(width)
        .debug_selector(|| REVIEW_SIDE_SELECTOR.to_owned())
        .child(tab_bar(props, on_action))
        .child(div().id(REVIEW_SIDE_BODY_ID).flex_1().min_h_0().overflow_y_scroll().child(content))
}
