use gpui::prelude::*;
use std::rc::Rc;

use gpui::{AnyElement, Div, KeyDownEvent, ScrollHandle, SharedString, Stateful, div, px, rgb};

use crate::atoms::{
    BadgeTone, ButtonKind, IconName, TooltipExt, action_click, badge, button, count_badge,
    edit_action, icon_badge, meta_text, muted_text, pressable, section_title, text_action,
    text_input, toned_bar,
};
use crate::copy;
use crate::element_ids::{
    KEY_ESCAPE, REVIEW_ANALYSIS_EMPTY_SELECTOR, REVIEW_CHECK_RERUN_CONFIRMATION,
    REVIEW_CHECKS_EMPTY_SELECTOR, REVIEW_DISCARD_ID, REVIEW_DRAFTS_ID, REVIEW_GROUPS_TOGGLE_ID,
    REVIEW_PENDING_EMPTY_SELECTOR, REVIEW_PENDING_FOOTER_SELECTOR, REVIEW_SIDE_BODY_ID,
    REVIEW_SIDE_SELECTOR, REVIEW_SIDE_TAB_ANALYSIS_ID, REVIEW_SIDE_TAB_CHECKS_ID,
    REVIEW_SIDE_TAB_OVERVIEW_ID, REVIEW_SIDE_TAB_PENDING_ID, REVIEW_SIDE_TAB_THREADS_ID,
    REVIEW_STACK_EMPTY_SELECTOR, REVIEW_SUBMIT_ID, REVIEW_THREADS_EMPTY_SELECTOR,
    REVIEW_VERDICT_PREFIX, review_check_bar_id, review_check_browser_id, review_check_id,
    review_check_jump_id, review_check_open_log_id, review_check_rerun_id, review_group_file_id,
    review_group_id, review_pending_body_id, review_pending_cancel_id, review_pending_delete_id,
    review_pending_edit_id, review_pending_field_id, review_pending_recovery_id,
    review_pending_save_id, review_stack_layer_id, review_thread_id, verdict_id,
};
use crate::model::{
    AnalysisState, CheckRun, CiInsightsBody, DraftPhase, DraftRecovery, DraftRecoveryAction,
    GroupFile, OwnershipRows, PendingControls, PendingRow, ReviewCheck, ReviewCheckState,
    ReviewGroupRow, ReviewIntent, ReviewSideTab, ReviewStackLayer, ReviewStackNav, ReviewThread,
    ReviewThreadState, ReviewThreadsStatus, ReviewVerdict, ThreadUi, updated_ago,
};
use crate::molecules::{
    CentreTabView, ThreadAction, ThreadFace, centre_bar, centre_tab, changed_file_row,
    disabled_radio_row, empty_state, icon_empty_state, ownership_section, plain_comment_body,
    radio_row,
};
use crate::organisms::provider_review::{ReviewAction, ReviewHandler, VerdictControl};
use crate::organisms::{ci_insights_content, danger_tint_panel, discard_confirmation};
use crate::theme;
use gpui_base::v_flex;

pub struct PendingEdit<'a> {
    pub index: usize,
    pub buffer: &'a str,
    pub blocked: Option<&'static str>,
}

#[derive(Clone, Copy)]
pub struct RerunUi<'a> {
    pub in_flight: bool,
    pub confirming: Option<&'a str>,
}

pub struct ReviewSide<'a> {
    pub tab: ReviewSideTab,
    pub threads: &'a [ReviewThread],
    pub thread_ui: &'a ThreadUi,
    pub scroll: &'a ScrollHandle,
    pub threads_status: ReviewThreadsStatus,
    pub checks: &'a [ReviewCheck],
    pub check_runs: &'a [CheckRun],
    pub now_seconds: i64,
    pub checks_unavailable: bool,
    pub rerun: RerunUi<'a>,
    pub ci: Option<&'a CiInsightsBody>,
    pub pending: &'a [PendingRow],
    pub pending_phase: DraftPhase,
    pub pending_controls: PendingControls,
    pub pending_edit: Option<PendingEdit<'a>>,
    pub verdicts: &'a [VerdictControl],
    pub verdict: Option<ReviewVerdict>,
    pub analysis: Option<&'a ReviewIntent>,
    pub group_files: &'a [GroupFile<'a>],
    pub selected_file: Option<usize>,
    pub analysis_state: &'a AnalysisState,
    pub stack: &'a ReviewStackNav,
    pub ownership: &'a OwnershipRows,
}

fn tab_view(tab: ReviewSideTab, props: &ReviewSide<'_>) -> CentreTabView {
    let (id, label, count) = match tab {
        ReviewSideTab::Overview => (REVIEW_SIDE_TAB_OVERVIEW_ID, copy::REVIEW_SIDE_OVERVIEW, None),
        ReviewSideTab::Threads => (
            REVIEW_SIDE_TAB_THREADS_ID,
            copy::REVIEW_SIDE_TAB_THREADS,
            (props.threads_status == ReviewThreadsStatus::Loaded).then_some(props.threads.len()),
        ),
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
    let checks_failed = props.checks.iter().any(|check| check.state == ReviewCheckState::Failed);
    let tone = match tab {
        ReviewSideTab::Checks if checks_failed => Some(BadgeTone::Danger),
        ReviewSideTab::Pending => Some(BadgeTone::Accent),
        _ => None,
    };
    CentreTabView { id, label, count, tone, selected: props.tab == tab }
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

fn group_header(title: impl Into<SharedString>, count: usize) -> Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(section_title(title))
        .child(count_badge(count.to_string()))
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

fn thread_card(
    index: usize,
    thread: &ReviewThread,
    ui: &ThreadUi,
    on_action: &ReviewHandler,
) -> Div {
    let palette = theme::palette();
    let on_thread: ThreadAction = {
        let handler = on_action.clone();
        Rc::new(move |intent, cx| handler(ReviewAction::Thread(intent), cx))
    };
    let display = ui.view(index);
    let face = ThreadFace {
        side_pane: true,
        id: index,
        thread,
        display: &display,
        on_intent: Some(&on_thread),
    };
    v_flex()
        .gap_2()
        .p_2()
        .min_h(px(theme::REVIEW_THREAD_MIN_HEIGHT_PX))
        .border_1()
        .border_color(rgb(palette.border))
        .rounded(px(theme::SURFACE_RADIUS_PX))
        .child(thread_location(index, thread, on_action))
        .children(face.comments())
}

fn collapsed_line(index: usize, thread: &ReviewThread, on_action: &ReviewHandler) -> AnyElement {
    let author = thread.comments.first().map(|comment| comment.author.clone());
    let row = div()
        .flex()
        .items_center()
        .gap_2()
        .overflow_hidden()
        .child(div().truncate().child(thread.location.clone()))
        .children(author.map(meta_text))
        .children(
            (thread.state == ReviewThreadState::Resolved)
                .then(|| badge(copy::REVIEW_THREADS_RESOLVED, BadgeTone::Success)),
        );
    pressable(
        row,
        review_thread_id(index),
        thread.path.is_some(),
        action_click(on_action, ReviewAction::RevealThread(index)),
    )
    .into_any_element()
}

pub fn thread_slot(threads: &[ReviewThread], index: usize) -> Option<usize> {
    let mut slot = 0;
    for state in ReviewThreadState::ORDERED {
        let count = threads.iter().filter(|thread| thread.state == state).count();
        if count == 0 {
            continue;
        }
        let position = threads
            .iter()
            .enumerate()
            .filter(|(_, thread)| thread.state == state)
            .position(|(member, _)| member == index);
        if let Some(position) = position {
            return Some(slot + 1 + position);
        }
        slot += 1 + count;
    }
    None
}

fn threads_rows(props: &ReviewSide<'_>, on_action: &ReviewHandler) -> Vec<AnyElement> {
    match props.threads_status {
        ReviewThreadsStatus::Loading => {
            return vec![
                super::provider_review::skeleton_column(theme::REVIEW_SKELETON_SIDE_LINES)
                    .into_any_element(),
            ];
        }
        ReviewThreadsStatus::Failed => return Vec::new(),
        ReviewThreadsStatus::Loaded if props.threads.is_empty() => {
            return vec![
                empty_state(copy::REVIEW_THREADS_EMPTY, None, REVIEW_THREADS_EMPTY_SELECTOR)
                    .into_any_element(),
            ];
        }
        ReviewThreadsStatus::Loaded => {}
    }
    ReviewThreadState::ORDERED
        .iter()
        .flat_map(|state| {
            let members: Vec<(usize, &ReviewThread)> = props
                .threads
                .iter()
                .enumerate()
                .filter(|(_, thread)| thread.state == *state)
                .collect();
            let header = (!members.is_empty()).then(|| {
                group_header(copy::thread_state_title(*state), members.len()).into_any_element()
            });
            let rows = members.into_iter().map(|(index, thread)| {
                if props.thread_ui.is_open(thread, index) {
                    thread_card(index, thread, props.thread_ui, on_action).into_any_element()
                } else {
                    collapsed_line(index, thread, on_action)
                }
            });
            header.into_iter().chain(rows).collect::<Vec<_>>()
        })
        .collect()
}

pub(super) fn check_badge(state: ReviewCheckState) -> Div {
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

fn check_actions(
    index: usize,
    check: &ReviewCheck,
    rerun: RerunUi<'_>,
    on_action: &ReviewHandler,
) -> Vec<AnyElement> {
    match (&check.job_id, check.state) {
        (Some(job_id), ReviewCheckState::Failed) => [
            text_action(
                review_check_open_log_id(index),
                copy::REVIEW_CHECK_OPEN_LOG,
                true,
                action_click(
                    on_action,
                    ReviewAction::OpenCheck { job_id: job_id.clone(), at_error: false },
                ),
            )
            .into_any_element(),
            text_action(
                review_check_jump_id(index),
                copy::REVIEW_CHECK_JUMP_TO_ERROR,
                true,
                action_click(
                    on_action,
                    ReviewAction::OpenCheck { job_id: job_id.clone(), at_error: true },
                ),
            )
            .into_any_element(),
        ]
        .into_iter()
        .chain((!check.outdated).then(|| {
            text_action(
                review_check_rerun_id(index),
                copy::REVIEW_CHECK_RERUN,
                !rerun.in_flight,
                action_click(on_action, ReviewAction::RerunCheckJob(job_id.clone())),
            )
            .into_any_element()
        }))
        .collect(),
        (Some(_), _) => Vec::new(),
        (None, _) => check
            .url
            .clone()
            .map(|url| {
                text_action(
                    review_check_browser_id(index),
                    copy::REPO_PR_OPEN_BROWSER,
                    true,
                    action_click(on_action, ReviewAction::OpenCheckUrl(url)),
                )
                .into_any_element()
            })
            .into_iter()
            .collect(),
    }
}

fn check_bar_row(index: usize, check: &ReviewCheck) -> Option<AnyElement> {
    let bar = check.bar.as_ref()?;
    let palette = theme::palette();
    let color = if check.state == ReviewCheckState::Failed {
        palette.danger
    } else {
        palette.control_border
    };
    Some(
        toned_bar(bar.percent, color)
            .id(review_check_bar_id(index))
            .hint(bar.hint.clone())
            .into_any_element(),
    )
}

fn failure_excerpt(excerpt: SharedString) -> Div {
    muted_text(excerpt).font_family(theme::MONO_FONT_FAMILY).min_w_0().truncate()
}

fn check_row(
    index: usize,
    check: &ReviewCheck,
    rerun: RerunUi<'_>,
    on_action: &ReviewHandler,
) -> AnyElement {
    let failed = check.state == ReviewCheckState::Failed;
    let head = div()
        .flex()
        .items_center()
        .gap_2()
        .child(check_badge(check.state))
        .child(div().flex_1().min_w_0().truncate().child(check.name.clone()))
        .children(check.outdated.then(|| badge(copy::REVIEW_CHECK_OUTDATED, BadgeTone::Warning)))
        .children(check.workflow.clone().map(meta_text))
        .children(check.duration.label().map(meta_text));
    let head = match (&check.job_id, failed) {
        (Some(job_id), false) => pressable(
            head,
            review_check_id(index),
            true,
            action_click(
                on_action,
                ReviewAction::OpenCheck { job_id: job_id.clone(), at_error: false },
            ),
        )
        .into_any_element(),
        _ => head.into_any_element(),
    };
    let confirming = check.job_id.is_some() && check.job_id.as_deref() == rerun.confirming;
    let actions =
        if confirming { Vec::new() } else { check_actions(index, check, rerun, on_action) };
    let confirmation = confirming.then(|| {
        discard_confirmation(
            REVIEW_CHECK_RERUN_CONFIRMATION,
            copy::REVIEW_CHECK_RERUN_TITLE,
            &check.name,
            copy::REVIEW_CHECK_RERUN_WARNING,
            copy::REVIEW_CHECK_RERUN,
            Box::new(action_click(on_action, ReviewAction::ConfirmRerunCheckJob)),
            Box::new(action_click(on_action, ReviewAction::CancelRerunCheckJob)),
        )
    });
    let row = if failed { danger_tint_panel().gap_1() } else { v_flex().gap_1() };
    row.child(head)
        .children(check_bar_row(index, check))
        .children(check.failure_excerpt.clone().filter(|_| failed).map(failure_excerpt))
        .children(
            (!actions.is_empty()).then(|| div().flex().items_center().gap_3().children(actions)),
        )
        .children(confirmation)
        .into_any_element()
}

fn checks_body(props: &ReviewSide<'_>, on_action: &ReviewHandler) -> Div {
    let body = v_flex().gap_3().p_3();
    let trends = props.ci.map(|ci| {
        v_flex().gap_2().child(section_title(copy::CI_TITLE)).child(ci_insights_content(ci))
    });
    if props.checks.is_empty() {
        let line = if props.checks_unavailable {
            copy::REVIEW_CHECKS_UNAVAILABLE
        } else {
            copy::REVIEW_CHECKS_EMPTY
        };
        return body
            .child(icon_empty_state(IconName::CircleDot, line, REVIEW_CHECKS_EMPTY_SELECTOR))
            .children(trends);
    }
    body.children(props.check_runs.iter().map(|run| check_run_section(run, props, on_action)))
        .children(trends)
}

fn run_title(run: &CheckRun, now_seconds: i64) -> SharedString {
    match &run.label {
        Some(label) => SharedString::from(copy::review_check_run_header(
            label,
            run.started.map(|started| updated_ago(now_seconds, started)).as_deref(),
            run.attempt,
            run.total.as_deref(),
        )),
        None => SharedString::from(copy::REVIEW_CHECK_OTHER_CHECKS),
    }
}

fn check_run_section(run: &CheckRun, props: &ReviewSide<'_>, on_action: &ReviewHandler) -> Div {
    let rows = props
        .checks
        .iter()
        .enumerate()
        .skip(run.rows.start)
        .take(run.rows.len())
        .map(|(index, check)| check_row(index, check, props.rerun, on_action));
    v_flex()
        .gap_2()
        .child(group_header(run_title(run, props.now_seconds), run.rows.len()))
        .child(v_flex().gap_2().children(rows))
}

fn intent_section(intent: &ReviewIntent) -> Div {
    v_flex()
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

fn group_file_rows(props: &ReviewSide<'_>, on_action: &ReviewHandler) -> Vec<AnyElement> {
    props
        .group_files
        .iter()
        .map(|file| match file {
            GroupFile::Loaded(index, entry) => div()
                .h(px(theme::REF_ROW_HEIGHT_PX))
                .child(changed_file_row(
                    review_group_file_id(*index),
                    entry.path.clone(),
                    0,
                    entry,
                    props.selected_file == Some(*index),
                    None,
                    action_click(on_action, ReviewAction::SelectFile(*index)),
                ))
                .into_any_element(),
            GroupFile::Unloaded(path) => div()
                .flex()
                .items_center()
                .gap_2()
                .h(px(theme::REF_ROW_HEIGHT_PX))
                .px(px(theme::PANEL_PADDING_X_PX))
                .text_sm()
                .child(div().flex_1().min_w_0().truncate().child(SharedString::from(*path)))
                .child(meta_text(copy::REVIEW_GROUP_FILE_UNLOADED))
                .into_any_element(),
        })
        .collect()
}

fn group_card(
    index: usize,
    group: &ReviewGroupRow,
    selected: bool,
    props: &ReviewSide<'_>,
    on_action: &ReviewHandler,
) -> Div {
    let palette = theme::palette();
    let header = div()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .text_sm()
                .child(badge(group.order.to_string(), BadgeTone::Info))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(SharedString::from(group.title.clone())),
                )
                .child(meta_text(copy::changed_files(group.paths.len()))),
        )
        .child(meta_text(SharedString::from(group.why.clone())));
    v_flex()
        .gap_2()
        .p_2()
        .border_1()
        .border_color(rgb(if selected { palette.accent } else { palette.border }))
        .rounded(px(theme::SURFACE_RADIUS_PX))
        .child(pressable(
            header,
            review_group_id(index),
            true,
            action_click(on_action, ReviewAction::SelectGroup(index)),
        ))
        .children(selected.then(|| group_file_rows(props, on_action)).into_iter().flatten())
}

fn groups_section(
    intent: &ReviewIntent,
    props: &ReviewSide<'_>,
    on_action: &ReviewHandler,
) -> Option<Div> {
    (!intent.groups.is_empty()).then(|| {
        v_flex()
            .gap_2()
            .child(group_header(copy::REVIEW_ANALYSIS_GROUPS, intent.groups.len()))
            .children(intent.visible_groups().iter().enumerate().map(|(index, group)| {
                let selected = intent.selected_group() == Some(index);
                group_card(index, group, selected, props, on_action)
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
                v_flex()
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
    Some(icon_empty_state(IconName::GitBranch, line, REVIEW_STACK_EMPTY_SELECTOR))
}

fn analysis_body(props: &ReviewSide<'_>, on_action: &ReviewHandler) -> Div {
    let body = v_flex().gap_3().p_3();
    let body = match (props.analysis, props.analysis_state) {
        (Some(intent), _) => {
            body.child(intent_section(intent)).children(groups_section(intent, props, on_action))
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

fn pending_editor(
    index: usize,
    edit: &PendingEdit<'_>,
    busy: bool,
    on_action: &ReviewHandler,
) -> Div {
    let dismiss = Rc::clone(on_action);
    v_flex()
        .gap_2()
        .on_key_down(move |event: &KeyDownEvent, _, cx| {
            if event.keystroke.key == KEY_ESCAPE {
                dismiss(ReviewAction::CancelDraftEdit, cx);
            }
        })
        .child(
            text_input(
                review_pending_field_id(index),
                edit.buffer,
                copy::REVIEW_PENDING_EDIT_PLACEHOLDER,
                edit_action(on_action, ReviewAction::TypeDraftEdit),
            )
            .multiline(theme::REVIEW_PENDING_EDIT_HEIGHT_PX)
            .tab_navigates()
            .autofocus(true)
            .readonly(busy)
            .invalid(edit.blocked.is_some()),
        )
        .child(
            div()
                .flex()
                .gap_2()
                .child(
                    button(
                        ButtonKind::Primary,
                        review_pending_save_id(index),
                        copy::REVIEW_PENDING_EDIT_SAVE,
                        edit.blocked.is_none() && !busy,
                        action_click(on_action, ReviewAction::SaveDraftComment),
                    )
                    .when_some(edit.blocked, |save, reason| save.hint(reason)),
                )
                .child(button(
                    ButtonKind::Secondary,
                    review_pending_cancel_id(index),
                    copy::REVIEW_PENDING_EDIT_CANCEL,
                    !busy,
                    action_click(on_action, ReviewAction::CancelDraftEdit),
                )),
        )
}

fn pending_actions(index: usize, enabled: bool, on_action: &ReviewHandler) -> Div {
    div()
        .flex()
        .gap_2()
        .child(button(
            ButtonKind::Secondary,
            review_pending_edit_id(index),
            copy::REVIEW_PENDING_EDIT,
            enabled,
            action_click(on_action, ReviewAction::BeginDraftEdit(index)),
        ))
        .child(button(
            ButtonKind::Danger,
            review_pending_delete_id(index),
            copy::REVIEW_PENDING_DELETE,
            enabled,
            action_click(on_action, ReviewAction::DeleteDraftComment(index)),
        ))
}

fn pending_card(
    index: usize,
    row: &PendingRow,
    props: &ReviewSide<'_>,
    on_action: &ReviewHandler,
) -> Div {
    let enabled = !props.pending_controls.busy
        && props.pending_controls.recovery.is_none()
        && props.pending_edit.is_none();
    let editing = props.pending_edit.as_ref().filter(|edit| edit.index == index);
    let card = v_flex()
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
        );
    match editing {
        Some(edit) => {
            card.child(pending_editor(index, edit, props.pending_controls.busy, on_action))
        }
        None => card
            .child(plain_comment_body(review_pending_body_id(index), &row.body))
            .child(pending_actions(index, enabled, on_action)),
    }
}

fn pending_footer(props: &ReviewSide<'_>, on_action: &ReviewHandler) -> Div {
    let palette = theme::palette();
    let controls = &props.pending_controls;
    let verdict = props.verdict;
    let open = verdict.filter(|_| props.pending_edit.is_none() && !controls.busy);
    let radios = props.verdicts.iter().map(|control| {
        let id = verdict_id(REVIEW_VERDICT_PREFIX, control.verdict.slug());
        match control.blocked {
            Some(reason) => {
                disabled_radio_row(id, control.verdict.label(), SharedString::from(reason))
                    .into_any_element()
            }
            None => radio_row(
                id,
                control.verdict.label(),
                None,
                Some(control.verdict) == verdict,
                Box::new(action_click(on_action, ReviewAction::SelectVerdict(control.verdict))),
            )
            .into_any_element(),
        }
    });
    let discard = (!props.pending.is_empty()).then(|| {
        button(
            ButtonKind::Danger,
            REVIEW_DISCARD_ID,
            controls.discard_label(),
            controls.discardable,
            action_click(on_action, ReviewAction::RecoverDraft(DraftRecoveryAction::Discard)),
        )
    });
    v_flex()
        .flex_none()
        .gap_2()
        .p_3()
        .border_t_1()
        .border_color(rgb(palette.border))
        .bg(rgb(palette.surface))
        .debug_selector(|| REVIEW_PENDING_FOOTER_SELECTOR.to_owned())
        .child(v_flex().children(radios))
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    muted_text(copy::review_pending_count(props.pending.len()))
                        .id(REVIEW_DRAFTS_ID)
                        .hint(copy::REVIEW_DRAFTS_HINT),
                )
                .child(div().flex_1())
                .children(discard)
                .child(match open {
                    Some(verdict) => button(
                        ButtonKind::Primary,
                        REVIEW_SUBMIT_ID,
                        copy::REVIEW_SUBMIT_REVIEW,
                        true,
                        action_click(on_action, ReviewAction::OpenSubmit(verdict)),
                    ),
                    None => button(
                        ButtonKind::Primary,
                        REVIEW_SUBMIT_ID,
                        copy::REVIEW_SUBMIT_REVIEW,
                        false,
                        |_, _, _| {},
                    )
                    .when(props.pending_edit.is_some(), |submit_button| {
                        submit_button.hint(copy::REVIEW_DRAFT_COMPOSER_OPEN)
                    }),
                }),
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
        DraftRecoveryAction::Discard => (ButtonKind::Danger, controls.discard_label()),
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
        v_flex().gap_2().child(div().text_sm().child(notice)).child(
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
    let body = v_flex().gap_3().p_3();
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
            return body.children(recovery_panel(&props.pending_controls, on_action)).children(
                props
                    .pending
                    .iter()
                    .enumerate()
                    .map(|(index, row)| pending_card(index, row, props, on_action)),
            );
        }
    };
    body.child(icon_empty_state(IconName::MessageSquare, line, REVIEW_PENDING_EMPTY_SELECTOR))
}

pub fn review_side_pane(
    width: f32,
    props: &ReviewSide<'_>,
    summary: Div,
    overview: Div,
    on_action: &ReviewHandler,
) -> Div {
    let scroller = div().id(REVIEW_SIDE_BODY_ID).flex_1().min_h_0().overflow_y_scroll();
    let content = match props.tab {
        ReviewSideTab::Overview => scroller.child(overview),
        ReviewSideTab::Threads => {
            scroller.flex().flex_col().gap_3().p_3().track_scroll(props.scroll).children(
                threads_rows(props, on_action).into_iter().map(|row| div().flex_none().child(row)),
            )
        }
        ReviewSideTab::Checks => scroller.child(checks_body(props, on_action)),
        ReviewSideTab::Pending => scroller.child(pending_body(props, on_action)),
        ReviewSideTab::Analysis => scroller.child(analysis_body(props, on_action)),
    };
    super::provider_review::pane(width)
        .debug_selector(|| REVIEW_SIDE_SELECTOR.to_owned())
        .child(summary)
        .child(tab_bar(props, on_action))
        .child(content)
        .children((props.tab == ReviewSideTab::Pending).then(|| pending_footer(props, on_action)))
}
