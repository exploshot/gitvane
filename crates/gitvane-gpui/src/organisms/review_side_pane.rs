use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    AnyElement, Div, FocusHandle, KeyDownEvent, MouseButton, ScrollHandle, SharedString, Stateful,
    div, px, rgb,
};

use crate::atoms::{
    BadgeTone, ButtonKind, IconName, action_click, badge, button, count_badge, icon_badge, log_row,
    meta_text, pressable, scrolled_rows, search_field, section_title, text_action, virtual_list,
};
use crate::copy;
use crate::element_ids::{
    REVIEW_ANALYSIS_EMPTY_SELECTOR, REVIEW_CHECK_LOG_BACK_ID, REVIEW_CHECK_LOG_BROWSER_ID,
    REVIEW_CHECK_LOG_EMPTY_SELECTOR, REVIEW_CHECK_LOG_FIND_ID, REVIEW_CHECK_LOG_FIND_INPUT_ID,
    REVIEW_CHECK_LOG_LIST_ID, REVIEW_CHECK_LOG_REFRESH_ID, REVIEW_CHECKS_EMPTY_SELECTOR,
    REVIEW_GROUPS_TOGGLE_ID, REVIEW_PENDING_EMPTY_SELECTOR, REVIEW_SIDE_BODY_ID,
    REVIEW_SIDE_SELECTOR, REVIEW_SIDE_TAB_ANALYSIS_ID, REVIEW_SIDE_TAB_CHECKS_ID,
    REVIEW_SIDE_TAB_OVERVIEW_ID, REVIEW_SIDE_TAB_PENDING_ID, REVIEW_SIDE_TAB_THREADS_ID,
    REVIEW_STACK_EMPTY_SELECTOR, REVIEW_THREADS_EMPTY_SELECTOR, review_check_browser_id,
    review_check_id, review_pending_delete_id, review_pending_edit_id, review_pending_recovery_id,
    review_stack_layer_id, review_thread_id,
};
use crate::model::{
    AnalysisState, CheckLog, CheckLogPhase, DraftPhase, DraftRecovery, DraftRecoveryAction,
    OwnershipRows, PendingControls, PendingRow, ReviewCheck, ReviewCheckState, ReviewIntent,
    ReviewSideTab, ReviewStackLayer, ReviewStackNav, ReviewThread, ReviewThreadState,
};
use crate::molecules::{
    CentreTabView, FindBarHandlers, centre_bar, centre_tab, empty_state, find_bar,
    ownership_section,
};
use crate::organisms::provider_review::{ReviewAction, ReviewHandler};
use crate::theme;

const RESOLVED_COMMENT_LIMIT: usize = 1;

pub struct ReviewSide<'a> {
    pub tab: ReviewSideTab,
    pub threads: &'a [ReviewThread],
    pub comments_unavailable: bool,
    pub checks: &'a [ReviewCheck],
    pub checks_unavailable: bool,
    pub check_log: Option<&'a CheckLog>,
    pub check_log_scroll: &'a ScrollHandle,
    pub check_log_find_focus: &'a FocusHandle,
    pub check_log_find_focused: bool,
    pub pending: &'a [PendingRow],
    pub pending_phase: DraftPhase,
    pub pending_controls: PendingControls,
    pub analysis: Option<&'a ReviewIntent>,
    pub analysis_state: &'a AnalysisState,
    pub stack: &'a ReviewStackNav,
    pub ownership: &'a OwnershipRows,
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
        ReviewSideTab::Analysis => {
            (REVIEW_SIDE_TAB_ANALYSIS_ID, copy::REVIEW_SIDE_TAB_ANALYSIS, None)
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
        .children(check.outdated.then(|| badge(copy::REVIEW_CHECK_OUTDATED, BadgeTone::Warning)))
        .children(check.workflow.clone().map(meta_text));
    match &check.job_id {
        Some(job_id) => pressable(
            row,
            review_check_id(index),
            true,
            action_click(on_action, ReviewAction::OpenCheck(job_id.clone())),
        )
        .into_any_element(),
        None => row
            .children(check.url.is_some().then(|| {
                text_action(
                    review_check_browser_id(index),
                    copy::REPO_PR_OPEN_BROWSER,
                    true,
                    action_click(on_action, ReviewAction::OpenCheckUrl(index)),
                )
            }))
            .into_any_element(),
    }
}

fn check_log_toolbar(log: &CheckLog, on_action: &ReviewHandler) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_2()
        .child(button(
            ButtonKind::Secondary,
            REVIEW_CHECK_LOG_BACK_ID,
            copy::REVIEW_CHECK_LOG_BACK,
            true,
            action_click(on_action, ReviewAction::CloseCheckLog),
        ))
        .child(button(
            ButtonKind::Secondary,
            REVIEW_CHECK_LOG_REFRESH_ID,
            copy::REFRESH,
            true,
            action_click(on_action, ReviewAction::RefreshCheckLog),
        ))
        .child(button(
            ButtonKind::Secondary,
            REVIEW_CHECK_LOG_FIND_ID,
            copy::REVIEW_CHECK_LOG_FIND,
            !log.find().is_open(),
            action_click(on_action, ReviewAction::OpenCheckLogFind),
        ))
        .child(button(
            ButtonKind::Secondary,
            REVIEW_CHECK_LOG_BROWSER_ID,
            copy::REPO_PR_OPEN_BROWSER,
            log.url().is_some(),
            action_click(on_action, ReviewAction::OpenCheckLogUrl),
        ))
}

fn check_log_find(log: &CheckLog, props: &ReviewSide<'_>, on_action: &ReviewHandler) -> Div {
    let key_handler = Rc::clone(on_action);
    let focus = props.check_log_find_focus.clone();
    let input = search_field(
        REVIEW_CHECK_LOG_FIND_INPUT_ID,
        log.find().query(),
        copy::REVIEW_CHECK_LOG_FIND_PLACEHOLDER,
        props.check_log_find_focused,
    )
    .flex_1()
    .min_w_0()
    .track_focus(props.check_log_find_focus)
    .on_mouse_down(MouseButton::Left, move |_, window, cx| window.focus(&focus, cx))
    .on_key_down(move |event: &KeyDownEvent, _, cx| {
        cx.stop_propagation();
        key_handler(ReviewAction::CheckLogFindKey(event.keystroke.clone()), cx)
    });
    let counter: SharedString = if log.query_pending() {
        SharedString::default()
    } else {
        copy::find_counter(log.position(), log.hit_count()).into()
    };
    find_bar(
        input,
        counter,
        log.hit_count() > 0,
        FindBarHandlers {
            previous: Box::new(action_click(on_action, ReviewAction::StepCheckLogFind(false))),
            next: Box::new(action_click(on_action, ReviewAction::StepCheckLogFind(true))),
            close: Box::new(action_click(on_action, ReviewAction::CloseCheckLogFind)),
        },
    )
}

fn check_log_body(log: &CheckLog, props: &ReviewSide<'_>, on_action: &ReviewHandler) -> Div {
    let header = div()
        .flex()
        .flex_col()
        .gap_2()
        .p_3()
        .child(check_log_toolbar(log, on_action))
        .children(log.find().is_open().then(|| check_log_find(log, props, on_action)))
        .child(section_title(log.name().clone()))
        .children(log.truncated().then(|| meta_text(copy::REVIEW_CHECK_LOG_TRUNCATED)));
    let lines = log.lines();
    let content = match log.phase() {
        CheckLogPhase::Loading => {
            super::provider_review::skeleton_column(theme::REVIEW_SKELETON_SIDE_LINES)
        }
        CheckLogPhase::Failed => div(),
        CheckLogPhase::Pending => div().p_3().child(empty_state(
            copy::REVIEW_CHECK_LOG_PENDING,
            None,
            REVIEW_CHECK_LOG_EMPTY_SELECTOR,
        )),
        CheckLogPhase::Ready if lines.is_empty() => div().p_3().child(empty_state(
            copy::REVIEW_CHECK_LOG_EMPTY,
            None,
            REVIEW_CHECK_LOG_EMPTY_SELECTOR,
        )),
        CheckLogPhase::Ready => {
            let window = scrolled_rows(props.check_log_scroll, lines.len(), theme::LOG_ROW_PX);
            let rows = lines[window.clone()]
                .iter()
                .map(|line| {
                    log_row(line.clone()).font_family(theme::MONO_FONT_FAMILY).into_any_element()
                })
                .collect();
            div().flex().flex_col().flex_1().min_h_0().px_3().child(virtual_list(
                REVIEW_CHECK_LOG_LIST_ID,
                props.check_log_scroll,
                lines.len(),
                window,
                theme::LOG_ROW_PX,
                rows,
            ))
        }
    };
    div().flex().flex_col().flex_1().min_h_0().child(header).child(content)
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

fn intent_section(intent: &ReviewIntent) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(section_title(copy::REVIEW_ANALYSIS_INTENT))
        .child(
            div()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(SharedString::from(intent.intent.clone())),
        )
        .child(div().text_sm().child(SharedString::from(intent.summary.clone())))
        .children(intent.confidence.map(|percent| meta_text(copy::review_confidence(percent))))
}

fn groups_section(intent: &ReviewIntent, on_action: &ReviewHandler) -> Option<Div> {
    (!intent.groups.is_empty()).then(|| {
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(group_header(copy::REVIEW_ANALYSIS_GROUPS, intent.groups.len()))
            .children(intent.visible_groups().iter().map(|group| {
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_sm()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(SharedString::from(group.title.clone())),
                    )
                    .child(meta_text(copy::changed_files(group.file_count as usize)))
            }))
            .children(intent.groups_overflow().map(|label| {
                text_action(
                    REVIEW_GROUPS_TOGGLE_ID,
                    label,
                    true,
                    action_click(on_action, ReviewAction::ToggleGroups),
                )
            }))
    })
}

fn stack_layer_row(
    index: usize,
    layer: &ReviewStackLayer,
    on_action: &ReviewHandler,
) -> AnyElement {
    let marker = match (layer.current, layer.number) {
        (true, _) => badge(copy::REVIEW_STACK_CURRENT, BadgeTone::Info),
        (false, Some(number)) => badge(copy::pr_number(number), BadgeTone::Neutral),
        (false, None) => meta_text(copy::REVIEW_STACK_UNBOUND),
    };
    let row = div()
        .flex()
        .items_center()
        .gap_2()
        .child(icon_badge(IconName::GitBranch, layer.branch.clone(), BadgeTone::Neutral))
        .child(div().flex_1())
        .child(marker);
    pressable(
        row,
        review_stack_layer_id(index),
        !layer.current && layer.number.is_some(),
        action_click(on_action, ReviewAction::OpenStackLayer(index)),
    )
    .into_any_element()
}

fn stack_section(stack: &ReviewStackNav, on_action: &ReviewHandler) -> Option<Div> {
    let line = match stack {
        ReviewStackNav::Pending | ReviewStackNav::Failed => return None,
        ReviewStackNav::Unlinked => copy::REVIEW_LINK_REQUIRED,
        ReviewStackNav::Absent => copy::REVIEW_STACK_ABSENT,
        ReviewStackNav::Layers(layers) => {
            return Some(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(group_header(copy::REVIEW_STACK_TITLE, layers.len()))
                    .children(
                        layers
                            .iter()
                            .enumerate()
                            .map(|(index, layer)| stack_layer_row(index, layer, on_action)),
                    ),
            );
        }
    };
    Some(empty_state(line, None, REVIEW_STACK_EMPTY_SELECTOR))
}

fn analysis_body(props: &ReviewSide<'_>, on_action: &ReviewHandler) -> Div {
    let body = div().flex().flex_col().gap_3().p_3();
    let body = match (props.analysis, props.analysis_state) {
        (Some(intent), _) => {
            body.child(intent_section(intent)).children(groups_section(intent, on_action))
        }
        (None, AnalysisState::Idle | AnalysisState::Loading | AnalysisState::Ready(_)) => {
            body.child(super::provider_review::skeleton_column(theme::REVIEW_SKELETON_SIDE_LINES))
        }
        (None, AnalysisState::Absent) => body.child(empty_state(
            copy::REVIEW_ANALYSIS_EMPTY,
            None,
            REVIEW_ANALYSIS_EMPTY_SELECTOR,
        )),
        (None, AnalysisState::Failed | AnalysisState::Unlinked) => body,
    };
    body.children(stack_section(props.stack, on_action))
        .children(ownership_section(props.ownership))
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
    let content = match (props.tab, props.check_log) {
        (ReviewSideTab::Checks, Some(log)) => {
            check_log_body(log, props, on_action).into_any_element()
        }
        (tab, _) => {
            let body = match tab {
                ReviewSideTab::Overview => overview,
                ReviewSideTab::Threads => threads_body(props, on_action),
                ReviewSideTab::Checks => checks_body(props, on_action),
                ReviewSideTab::Pending => pending_body(props, on_action),
                ReviewSideTab::Analysis => analysis_body(props, on_action),
            };
            div()
                .id(REVIEW_SIDE_BODY_ID)
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .child(body)
                .into_any_element()
        }
    };
    super::provider_review::pane(width)
        .debug_selector(|| REVIEW_SIDE_SELECTOR.to_owned())
        .child(tab_bar(props, on_action))
        .child(content)
}
