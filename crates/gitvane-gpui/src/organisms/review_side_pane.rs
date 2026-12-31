use crate::molecules::content_layout as layout;
use crate::organisms::modal_around;
use gpui::prelude::*;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{AnyElement, Div, ElementId, ListState, SharedString, Stateful, div, px, rgb};

use crate::atoms::{
    ActionHandler, BadgeTone, ButtonKind, ConfirmKeys, CountStyle, IconButtonKind, IconName,
    ScrollRegion, SurfaceVariant, TooltipExt, action_click, action_press, action_press_if, badge,
    button, count_pill, highlight_card, icon, icon_badge, icon_button, measured_list, meta_text,
    muted_text, order_circle, pressable, resize_list, section_title, side_card, surface,
    text_action, toned_bar, underline_tab,
};
use crate::copy;
use crate::element_ids::{
    REVIEW_ANALYSIS_EMPTY_SELECTOR, REVIEW_CHECKS_EMPTY_SELECTOR, REVIEW_DISCARD_ID,
    REVIEW_DRAFTS_ID, REVIEW_GROUP_SCOPE_ID, REVIEW_GROUPS_TOGGLE_ID,
    REVIEW_PENDING_EMPTY_SELECTOR, REVIEW_PENDING_FOOTER_SELECTOR,
    REVIEW_PROVIDER_PENDING_APPROVE_ID, REVIEW_PROVIDER_PENDING_CANCEL_ID,
    REVIEW_PROVIDER_PENDING_COMMENT_ID, REVIEW_PROVIDER_PENDING_CONFIRM_ID,
    REVIEW_PROVIDER_PENDING_DELETE_ID, REVIEW_PROVIDER_PENDING_EDIT_ID, REVIEW_PROVIDER_PENDING_ID,
    REVIEW_PROVIDER_PENDING_REQUEST_CHANGES_ID, REVIEW_SIDE_BODY_ID, REVIEW_SIDE_SELECTOR,
    REVIEW_SIDE_TAB_ANALYSIS_ID, REVIEW_SIDE_TAB_CHECKS_ID, REVIEW_SIDE_TAB_COMMITS_ID,
    REVIEW_SIDE_TAB_OVERVIEW_ID, REVIEW_SIDE_TAB_PENDING_ID, REVIEW_SIDE_TAB_THREADS_ID,
    REVIEW_SIDE_TABS_ID, REVIEW_STACK_CHOICE_ID, REVIEW_STACK_CLOSE_ID, REVIEW_STACK_KEYS_ID,
    REVIEW_THREADS_CLEAR_ID, REVIEW_THREADS_COLLAPSE_ID, REVIEW_THREADS_COMPOSE_ID,
    REVIEW_THREADS_EMPTY_SELECTOR, REVIEW_THREADS_EXPAND_ID, REVIEW_THREADS_TOOLBAR_ID, choice_id,
    review_check_bar_id, review_check_id, review_group_file_id, review_group_id,
    review_group_notes_id, review_group_section_id, review_pending_body_id,
    review_pending_cancel_id, review_pending_delete_id, review_pending_edit_id,
    review_pending_field_id, review_pending_on_file_id, review_pending_recovery_id,
    review_pending_save_id, review_stack_layer_id, review_thread_filter_id, review_thread_id,
};
use crate::model::{
    AnalysisState, CheckRun, CiInsightsBody, DraftPhase, DraftRecovery, DraftRecoveryAction,
    GroupFile, OwnershipRows, PendingControls, PendingRow, ReviewCheck, ReviewCheckState,
    ReviewGroupRow, ReviewIntent, ReviewRuns, ReviewRunsIntent, ReviewSideTab, ReviewStack,
    ReviewStackLayer, ReviewStackNav, ReviewThread, ReviewThreadState, ReviewThreadsStatus,
    ThreadFilter, ThreadListIntent, ThreadUi, grouped_threads, updated_ago,
};
use crate::molecules::{
    CentreTabView, DraftEditor, changed_file_row, draft_editor, empty_state, icon_empty_state,
    open_run_control, ownership_section, section_caption, toggle_chip,
};
use crate::organisms::provider_review::{ReviewAction, ReviewHandler};
use crate::organisms::{
    CommitList, ReviewNotes, ci_insights_content, danger_tint_panel, review_commits,
    review_notes_block,
};
use crate::organisms::{ThreadAction, ThreadFace, ThreadIntent, plain_comment_body, thread_header};
use crate::shortcuts::{REVIEW_NEXT_THREAD_KEY, REVIEW_PREVIOUS_THREAD_KEY};
use crate::theme::{self, ThemeStyle};
use gpui_base::v_flex;
use shared_types::DiffSide;
use shared_types::provider::{ProviderPendingReview, ProviderReviewAction};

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
    pub threads: &'a [Arc<ReviewThread>],
    pub thread_ui: &'a ThreadUi,
    pub list: &'a ListState,
    pub threads_status: ReviewThreadsStatus,
    pub pending_review: Option<&'a ProviderPendingReview>,
    pub confirming_pending_delete: bool,
    pub pending_busy: bool,
    pub pending_stale: bool,
    pub checks: &'a [ReviewCheck],
    pub checks_empty: ::texts::Text,
    pub check_runs: &'a [CheckRun],
    pub now_seconds: i64,
    pub ci: Option<&'a CiInsightsBody>,
    pub pending: &'a [PendingRow],
    pub pending_phase: DraftPhase,
    pub pending_controls: PendingControls,
    pub pending_edit: Option<PendingEdit<'a>>,
    pub analysis: Option<&'a ReviewIntent>,
    pub group_files: &'a [GroupFile<'a>],
    pub selected_file: Option<usize>,
    pub analysis_state: &'a AnalysisState,
    pub ownership: &'a OwnershipRows,
    pub runs: &'a ReviewRuns,
    pub notes: Option<ReviewNotes<'a>>,
    pub commits: CommitList<'a>,
}

fn tab_view(tab: ReviewSideTab, props: &ReviewSide<'_>) -> CentreTabView {
    let (id, label, count) = match tab {
        ReviewSideTab::Overview => (REVIEW_SIDE_TAB_OVERVIEW_ID, copy::REVIEW_SIDE_OVERVIEW, None),
        ReviewSideTab::Commits => (
            REVIEW_SIDE_TAB_COMMITS_ID,
            copy::REVIEW_SIDE_TAB_COMMITS,
            props.commits.listed.map(<[_]>::len),
        ),
        ReviewSideTab::Threads => (
            REVIEW_SIDE_TAB_THREADS_ID,
            copy::REVIEW_SIDE_TAB_THREADS,
            (props.threads_status == ReviewThreadsStatus::Loaded || !props.threads.is_empty())
                .then_some(props.threads.len()),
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
    CentreTabView { id, label: label.into(), count, tone, selected: props.tab == tab }
}

fn side_tab(
    tab: &CentreTabView,
    on_action: &ReviewHandler,
    side_tab: ReviewSideTab,
    more_loading: bool,
) -> AnyElement {
    let id: ElementId = tab.id.into();
    let selector = tab.id;
    let count = tab.count.map(|count| {
        if more_loading { copy::review_count_loading_more(count) } else { count.to_string() }
    });
    let hint = match &count {
        Some(count) => copy::review_tab_hint(&tab.label, count),
        None => tab.label.to_owned(),
    };
    pressable(
        underline_tab(div().debug_selector(move || selector.to_owned()), tab.selected)
            .child(SharedString::from(tab.label))
            .children(count.map(|count| {
                count_pill(count, tab.tone.map_or(CountStyle::Pill, CountStyle::Tone))
            })),
        id,
        action_press(on_action, ReviewAction::SelectSideTab(side_tab)),
    )
    .hint(hint)
    .into_any_element()
}

fn step_hint() -> String {
    copy::review_threads_step_hint(
        &REVIEW_NEXT_THREAD_KEY.tokens(),
        &REVIEW_PREVIOUS_THREAD_KEY.tokens(),
    )
}

fn tab_bar(props: &ReviewSide<'_>, on_action: &ReviewHandler) -> impl IntoElement {
    div()
        .flex()
        .flex_none()
        .h_auto()
        .scroll_x(REVIEW_SIDE_TABS_ID)
        .border_b_1()
        .border_color(rgb(theme::palette().panel_border))
        .children(ReviewSideTab::ORDERED.iter().map(|tab| {
            let more_loading = *tab == ReviewSideTab::Threads
                && props.threads_status == ReviewThreadsStatus::Loading;
            side_tab(&tab_view(*tab, props), on_action, *tab, more_loading)
        }))
}

fn thread_group_header(state: ReviewThreadState, count: usize) -> Div {
    section_caption(copy::thread_state_title(state), Some(count))
        .children((state == ReviewThreadState::Unresolved).then(step_hint).map(meta_text))
}

fn thread_location(
    index: usize,
    thread: &ReviewThread,
    open: bool,
    on_action: &ReviewHandler,
) -> AnyElement {
    let chevron = if open { IconName::ChevronDown } else { IconName::ChevronRight };
    let preview = (!open).then(|| thread.last_preview()).flatten();
    let id = review_thread_id(index);
    let selector = id.clone();
    pressable(
        layout::inline(layout::COMPACT)
            .child(icon(chevron, theme::palette().text_muted))
            .child(thread_header(thread).flex_1().min_w_0())
            .children(preview.map(|text| meta_text(text).min_w_0().truncate())),
        id,
        action_press(on_action, ReviewAction::Thread(ThreadIntent::Toggle(index))),
    )
    .debug_selector(move || selector.to_string())
    .into_any_element()
}

fn thread_card(
    index: usize,
    thread: &ReviewThread,
    ui: &ThreadUi,
    on_action: &ReviewHandler,
) -> Div {
    let on_thread: ThreadAction = {
        let handler = on_action.clone();
        Rc::new(move |intent, cx| handler(ReviewAction::Thread(intent), cx))
    };
    let display = ui.view(index, thread);
    let face = ThreadFace {
        side_pane: true,
        id: index,
        thread,
        display: &display,
        on_intent: Some(&on_thread),
    };
    side_card()
        .gap_2()
        .p_2()
        .min_h(px(theme::REVIEW_THREAD_MIN_HEIGHT_PX))
        .child(thread_location(index, thread, true, on_action))
        .children(face.comments())
}

const PENDING_REVIEW_SUBMITS: [(ProviderReviewAction, &str, ::texts::Text, ButtonKind); 3] = [
    (
        ProviderReviewAction::Comment,
        REVIEW_PROVIDER_PENDING_COMMENT_ID,
        copy::PENDING_REVIEW_COMMENT,
        ButtonKind::Secondary,
    ),
    (
        ProviderReviewAction::Approve,
        REVIEW_PROVIDER_PENDING_APPROVE_ID,
        copy::PENDING_REVIEW_APPROVE,
        ButtonKind::Primary,
    ),
    (
        ProviderReviewAction::RequestChanges,
        REVIEW_PROVIDER_PENDING_REQUEST_CHANGES_ID,
        copy::PENDING_REVIEW_REQUEST_CHANGES,
        ButtonKind::Danger,
    ),
];

fn provider_pending_card(
    pending: &ProviderPendingReview,
    confirming_delete: bool,
    busy: bool,
    stale: bool,
    on_action: &ReviewHandler,
) -> AnyElement {
    let body = if pending.body.trim().is_empty() {
        muted_text(copy::PENDING_REVIEW_EMPTY_BODY).into_any_element()
    } else {
        plain_comment_body(SharedString::from(REVIEW_PROVIDER_PENDING_ID), &pending.body)
            .into_any_element()
    };
    let submits = PENDING_REVIEW_SUBMITS.iter().map(|(action, id, label, kind)| {
        button(
            *kind,
            *id,
            *label,
            action_press_if(
                !busy && !stale,
                on_action,
                ReviewAction::SubmitProviderPending(*action),
            ),
        )
    });
    let danger = if confirming_delete {
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(meta_text(copy::PENDING_REVIEW_DELETE_ASK))
            .child(button(
                ButtonKind::Danger,
                REVIEW_PROVIDER_PENDING_CONFIRM_ID,
                copy::PENDING_REVIEW_DELETE,
                action_press_if(!busy, on_action, ReviewAction::ConfirmDeleteProviderPending),
            ))
            .child(button(
                ButtonKind::Secondary,
                REVIEW_PROVIDER_PENDING_CANCEL_ID,
                copy::CANCEL.as_str(),
                action_press_if(!busy, on_action, ReviewAction::CancelDeleteProviderPending),
            ))
    } else {
        layout::row(layout::NORMAL)
            .child(button(
                ButtonKind::Secondary,
                REVIEW_PROVIDER_PENDING_EDIT_ID,
                copy::PENDING_REVIEW_EDIT,
                action_press_if(!busy, on_action, ReviewAction::EditProviderPending),
            ))
            .child(button(
                ButtonKind::Danger,
                REVIEW_PROVIDER_PENDING_DELETE_ID,
                copy::PENDING_REVIEW_DELETE,
                action_press_if(!busy, on_action, ReviewAction::AskDeleteProviderPending),
            ))
    };
    side_card()
        .gap_2()
        .p_2()
        .child(section_title(copy::PENDING_REVIEW_TITLE))
        .child(body)
        .children(stale.then(|| muted_text(copy::REVIEW_PENDING_HEAD_MOVED)))
        .child(layout::wrap(layout::NORMAL).children(submits))
        .child(danger)
        .into_any_element()
}

enum ThreadEntry {
    Pending(Box<ProviderPendingReview>),
    Skeleton,
    Empty,
    NoMatch,
    GroupHeader(ReviewThreadState, usize),
    Thread(usize, Arc<ReviewThread>),
    Composer,
}

fn thread_entries(props: &ReviewSide<'_>) -> Vec<ThreadEntry> {
    let pending =
        props.pending_review.map(|pending| ThreadEntry::Pending(Box::new(pending.clone())));
    let placeholder = match props.threads_status {
        ReviewThreadsStatus::Loading => Some(ThreadEntry::Skeleton),
        ReviewThreadsStatus::Failed => None,
        ReviewThreadsStatus::Loaded => Some(ThreadEntry::Empty),
    }
    .filter(|_| props.threads.is_empty());
    let hidden = !props.threads.is_empty()
        && !props.threads.iter().any(|thread| props.thread_ui.shows(thread));
    let listed = grouped_threads(props.threads, props.thread_ui).flat_map(|group| {
        let header = ThreadEntry::GroupHeader(group.state, group.members.len());
        std::iter::once(header).chain(
            group
                .members
                .into_iter()
                .map(|(index, _)| ThreadEntry::Thread(index, Arc::clone(&props.threads[index]))),
        )
    });
    pending
        .into_iter()
        .chain(placeholder)
        .chain(hidden.then_some(ThreadEntry::NoMatch))
        .chain(listed)
        .chain(std::iter::once(ThreadEntry::Composer))
        .collect()
}

struct ThreadRows {
    entries: Vec<ThreadEntry>,
    thread_ui: ThreadUi,
    confirming_pending_delete: bool,
    pending_busy: bool,
    pending_stale: bool,
    on_action: ReviewHandler,
}

impl ThreadRows {
    fn row(&self, index: usize) -> Option<AnyElement> {
        let on_action = &self.on_action;
        Some(match self.entries.get(index)? {
            ThreadEntry::Pending(pending) => provider_pending_card(
                pending,
                self.confirming_pending_delete,
                self.pending_busy,
                self.pending_stale,
                on_action,
            ),
            ThreadEntry::Skeleton => {
                super::provider_review::skeleton_column(theme::REVIEW_SKELETON_SIDE_LINES)
                    .into_any_element()
            }
            ThreadEntry::Empty => {
                empty_state(copy::REVIEW_THREADS_EMPTY, None, REVIEW_THREADS_EMPTY_SELECTOR)
                    .into_any_element()
            }
            ThreadEntry::NoMatch => layout::column(layout::NORMAL)
                .child(muted_text(copy::REVIEW_THREADS_NO_MATCH))
                .child(button(
                    ButtonKind::Secondary,
                    REVIEW_THREADS_CLEAR_ID,
                    copy::REPO_PR_CLEAR_FILTERS,
                    action_press(
                        on_action,
                        ReviewAction::ThreadList(ThreadListIntent::ClearFilters),
                    ),
                ))
                .into_any_element(),
            ThreadEntry::GroupHeader(state, count) => {
                thread_group_header(*state, *count).into_any_element()
            }
            ThreadEntry::Thread(index, thread) => {
                if self.thread_ui.is_open(thread, *index) {
                    thread_card(*index, thread, &self.thread_ui, on_action).into_any_element()
                } else {
                    thread_location(*index, thread, false, on_action)
                }
            }
            ThreadEntry::Composer => conversation_composer(on_action),
        })
    }
}

fn conversation_composer(on_action: &ReviewHandler) -> AnyElement {
    button(
        ButtonKind::Secondary,
        REVIEW_THREADS_COMPOSE_ID,
        copy::REVIEW_CONVERSATION_COMMENT,
        action_press(on_action, ReviewAction::OpenConversationComment),
    )
    .into_any_element()
}

fn thread_toolbar(props: &ReviewSide<'_>, on_action: &ReviewHandler) -> impl IntoElement {
    let chips = ThreadFilter::ORDERED.iter().enumerate().map(|(position, filter)| {
        let count =
            props.threads.iter().filter(|thread| props.thread_ui.matches(*filter, thread)).count();
        let pressed = props.thread_ui.filtered_by(*filter);
        let unexplained =
            *filter == ThreadFilter::Mine && count == 0 && !props.thread_ui.viewer_known();
        let chip = toggle_chip(
            review_thread_filter_id(position),
            copy::counted_filter_chip(copy::thread_filter_title(*filter), count),
            pressed,
            count > 0,
            action_click(on_action, ReviewAction::ThreadList(ThreadListIntent::Filter(*filter))),
        );
        if unexplained { chip.hint(copy::REVIEW_THREADS_MINE_UNKNOWN) } else { chip }
    });
    let folds = [
        (REVIEW_THREADS_EXPAND_ID, copy::REVIEW_EXPAND_ALL, true),
        (REVIEW_THREADS_COLLAPSE_ID, copy::REVIEW_COLLAPSE_ALL, false),
    ]
    .map(|(id, label, open)| {
        let intent = ReviewAction::ThreadList(ThreadListIntent::SetOpen(open));
        button(ButtonKind::Ghost, id, label, action_press(on_action, intent))
    });
    div()
        .flex()
        .flex_none()
        .h_auto()
        .gap_1()
        .px_3()
        .py_1()
        .scroll_x(REVIEW_THREADS_TOOLBAR_ID)
        .children(chips)
        .children(folds)
}

fn threads_list(props: &ReviewSide<'_>, on_action: &ReviewHandler) -> Stateful<Div> {
    let rows = ThreadRows {
        entries: thread_entries(props),
        thread_ui: props.thread_ui.clone(),
        confirming_pending_delete: props.confirming_pending_delete,
        pending_busy: props.pending_busy,
        pending_stale: props.pending_stale,
        on_action: on_action.clone(),
    };
    resize_list(props.list, rows.entries.len(), theme::REVIEW_THREAD_MIN_HEIGHT_PX);
    let body = div().id(REVIEW_SIDE_BODY_ID);
    measured_list(REVIEW_SIDE_BODY_ID, props.list, body, move |index, _, _| {
        div()
            .w_full()
            .px_3()
            .pb_3()
            .when(index == 0, Styled::pt_3)
            .children(rows.row(index).map(|row| div().flex_none().child(row)))
            .into_any_element()
    })
}

pub(super) fn check_badge(state: ReviewCheckState) -> Div {
    match state {
        ReviewCheckState::Failed => {
            icon_badge(IconName::CircleX, copy::REVIEW_CHECK_FAILED, BadgeTone::Danger)
        }
        ReviewCheckState::Cancelled => {
            icon_badge(IconName::TriangleAlert, copy::REVIEW_CHECK_CANCELLED, BadgeTone::Warning)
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

fn check_row(index: usize, check: &ReviewCheck, on_action: &ReviewHandler) -> AnyElement {
    let failed = check.state == ReviewCheckState::Failed;
    let name = layout::flexible()
        .truncate()
        .child(check.name.clone())
        .when(failed, |name| name.text_color(rgb(theme::palette().danger)));
    let head = layout::inline(layout::NORMAL)
        .child(check_badge(check.state))
        .child(name)
        .children(check.outdated.then(|| badge(copy::REVIEW_CHECK_OUTDATED, BadgeTone::Warning)))
        .children(check.workflow.clone().map(meta_text))
        .children(check.duration.label().map(meta_text));
    let action = match (&check.job_id, failed) {
        (Some(job_id), true) => ReviewAction::JumpToCheckError(job_id.clone()),
        _ => ReviewAction::OpenCheck(Box::new(check.clone())),
    };
    let head = pressable(head, review_check_id(index), action_press(on_action, action));
    let row =
        if failed { danger_tint_panel().gap_1() } else { layout::column(layout::COMPACT).px_3() };
    row.child(head)
        .children(check_bar_row(index, check))
        .children(check.failure_excerpt.clone().filter(|_| failed).map(failure_excerpt))
        .into_any_element()
}

fn checks_body(props: &ReviewSide<'_>, on_action: &ReviewHandler) -> Div {
    let body = layout::column(layout::LOOSE).p_3();
    let trends = props.ci.map(|ci| {
        layout::column(layout::NORMAL)
            .child(section_title(copy::CI_TITLE))
            .child(ci_insights_content(ci))
    });
    if props.checks.is_empty() {
        return body
            .child(icon_empty_state(
                IconName::CircleDot,
                props.checks_empty,
                REVIEW_CHECKS_EMPTY_SELECTOR,
            ))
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
        .map(|(index, check)| check_row(index, check, on_action));
    check_group(run_title(run, props.now_seconds), run.rows.len(), rows)
}

pub(super) fn check_group<E: IntoElement>(
    title: SharedString,
    count: usize,
    rows: impl IntoIterator<Item = E>,
) -> Div {
    layout::column(layout::NORMAL)
        .child(
            layout::inline(layout::NORMAL)
                .child(section_title(title))
                .child(count_pill(count.to_string(), CountStyle::Pill)),
        )
        .child(layout::column(layout::NORMAL).children(rows))
}

fn intent_section(intent: &ReviewIntent) -> Div {
    layout::column(layout::COMPACT)
        .child(section_caption(copy::REVIEW_ANALYSIS_INTENT, None))
        .child(
            highlight_card()
                .child(
                    div()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(SharedString::from(intent.intent.clone())),
                )
                .child(muted_text(SharedString::from(intent.summary.clone())))
                .children(
                    intent.confidence.map(|percent| meta_text(copy::review_confidence(percent))),
                ),
        )
}

fn group_file_rows(props: &ReviewSide<'_>, on_action: &ReviewHandler) -> Vec<AnyElement> {
    props
        .group_files
        .iter()
        .map(|file| match file {
            GroupFile::Loaded(index, entry) => {
                let row = div().h(px(theme::sized(theme::ROW_H_PX))).flex_1().min_w_0().child(
                    changed_file_row(
                        review_group_file_id(*index),
                        entry.path.clone(),
                        0,
                        entry,
                        props.selected_file == Some(*index),
                        None,
                        action_click(on_action, ReviewAction::SelectFile(*index)),
                    ),
                );
                noted_file(*index, entry.path.as_ref(), row, props, on_action)
            }
            GroupFile::Unloaded(path) => layout::inline(layout::NORMAL)
                .h(px(theme::sized(theme::ROW_H_PX)))
                .px(px(theme::SPACE_16_PX))
                .type_primary()
                .child(layout::flexible().truncate().child(SharedString::from(*path)))
                .child(meta_text(copy::REVIEW_GROUP_FILE_UNLOADED))
                .into_any_element(),
        })
        .collect()
}

fn noted_file(
    index: usize,
    path: &str,
    row: Div,
    props: &ReviewSide<'_>,
    on_action: &ReviewHandler,
) -> AnyElement {
    let Some((intent, notes)) =
        props.analysis.and_then(|intent| Some((intent, intent.notes(path)?)))
    else {
        return row.into_any_element();
    };
    let open = intent.file_open(path);
    let (glyph, hint) = match open {
        true => (IconName::ChevronDown, copy::REVIEW_GROUP_NOTES_HIDE),
        false => (IconName::ChevronRight, copy::REVIEW_GROUP_NOTES_SHOW),
    };
    let toggle = icon_button(
        review_group_notes_id(index),
        glyph,
        hint,
        IconButtonKind::Compact,
        action_press(on_action, ReviewAction::ToggleGroupFile(path.to_owned())),
    );
    let head = layout::inline(layout::COMPACT).child(toggle).child(row);
    let body = open.then(|| {
        let sections = notes.section_tree.iter().flat_map(|tree| tree.sections.iter());
        layout::column(layout::NORMAL)
            .px(px(theme::SPACE_16_PX))
            .child(muted_text(SharedString::from(notes.explanation.clone())))
            .children(sections.enumerate().map(|(position, section)| {
                let line = section
                    .changed_line_ranges
                    .iter()
                    .find(|anchor| anchor.side == DiffSide::New)
                    .map(|anchor| anchor.line_start);
                let action = ReviewAction::OpenSection { path: path.to_owned(), line };
                let title = copy::review_section_title(&section.title, line);
                layout::column(layout::COMPACT)
                    .child(text_action(
                        review_group_section_id(index, position),
                        title,
                        action_press(on_action, action),
                    ))
                    .child(meta_text(SharedString::from(section.explanation.clone())))
            }))
    });
    layout::column(layout::COMPACT).child(head).children(body).into_any_element()
}

fn group_card(
    index: usize,
    group: &ReviewGroupRow,
    selected: bool,
    props: &ReviewSide<'_>,
    on_action: &ReviewHandler,
) -> Div {
    let palette = theme::palette();
    let header = div().flex().items_start().gap_2().child(order_circle(group.order)).child(
        v_flex()
            .flex_1()
            .min_w_0()
            .gap_1()
            .child(
                layout::inline(layout::NORMAL)
                    .type_primary()
                    .child(
                        layout::flexible()
                            .truncate()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(SharedString::from(group.title.clone())),
                    )
                    .child(meta_text(copy::changed_files(group.files.len()))),
            )
            .child(meta_text(SharedString::from(group.why.clone()))),
    );
    side_card()
        .gap_2()
        .p_2()
        .when(selected, |card| card.border_color(rgb(palette.accent)))
        .child(pressable(
            header,
            review_group_id(index),
            action_press(on_action, ReviewAction::SelectGroup(index)),
        ))
        .children(selected.then(|| group_file_rows(props, on_action)).into_iter().flatten())
        .children(selected.then(|| {
            text_action(
                REVIEW_GROUP_SCOPE_ID,
                copy::REVIEW_GROUP_SCOPE,
                action_press(on_action, ReviewAction::ScopeTreeToGroup),
            )
        }))
}

fn groups_section(
    intent: &ReviewIntent,
    props: &ReviewSide<'_>,
    on_action: &ReviewHandler,
) -> Option<Div> {
    (!intent.groups.is_empty()).then(|| {
        layout::column(layout::NORMAL)
            .child(section_caption(copy::REVIEW_ANALYSIS_GROUPS, Some(intent.groups.len())))
            .children(intent.visible_groups().iter().enumerate().map(|(index, group)| {
                let selected = intent.selected_group() == Some(index);
                group_card(index, group, selected, props, on_action)
            }))
            .children(intent.groups_overflow().map(|label| {
                text_action(
                    REVIEW_GROUPS_TOGGLE_ID,
                    label,
                    action_press(on_action, ReviewAction::ToggleGroups),
                )
            }))
    })
}

fn stack_choice(nav: &ReviewStackNav, on_action: &ReviewHandler) -> Option<Div> {
    let stacks = nav.stacks();
    let chosen = nav.chosen().map(|stack| &stack.id);
    (stacks.len() > 1).then(|| {
        layout::column(layout::COMPACT).child(muted_text(copy::REVIEW_STACK_CHOICE)).children(
            stacks.iter().enumerate().map(|(index, stack)| {
                let id = choice_id(REVIEW_STACK_CHOICE_ID, index);
                pressable(
                    underline_tab(div(), chosen == Some(&stack.id))
                        .child(SharedString::from(stack.label.clone())),
                    id,
                    action_press(on_action, ReviewAction::ChooseStack(index)),
                )
            }),
        )
    })
}

pub fn stack_modal(nav: &ReviewStackNav, on_action: &ReviewHandler) -> AnyElement {
    let gate = nav.chosen().and_then(|stack| stack.gate.as_ref());
    let others = nav.chosen().map_or(&[][..], |stack| stack.others.as_slice());
    let row = |(index, layer): (usize, &ReviewStackLayer)| {
        crate::molecules::stack_layer_row(
            review_stack_layer_id(index),
            layer,
            action_press_if(
                !layer.is_current() && layer.number.is_some(),
                on_action,
                ReviewAction::OpenStackLayer(index),
            ),
        )
    };
    let content = surface(SurfaceVariant::Menu)
        .w(px(theme::CONFIRM_MODAL_WIDTH_PX))
        .gap_2()
        .p_3()
        .child(
            layout::inline(layout::NORMAL)
                .child(section_title(copy::REVIEW_STACK_TITLE))
                .children(gate.map(|gate| badge(gate.label.clone(), gate.tone))),
        )
        .children(stack_choice(nav, on_action))
        .children(nav.layers().iter().enumerate().map(row))
        .children(
            nav.chosen()
                .is_some_and(ReviewStack::lower_layers_settled)
                .then(|| muted_text(copy::REVIEW_STACK_LOWER_SETTLED)),
        )
        .children((!others.is_empty()).then(|| muted_text(copy::REVIEW_STACK_OTHER_BRANCHES)))
        .children((nav.layers().len()..).zip(others).map(row))
        .child(text_action(
            REVIEW_STACK_CLOSE_ID,
            copy::REVIEW_STACK_CLOSE,
            action_press(on_action, ReviewAction::SetStackModal(false)),
        ));
    let cancel = Rc::clone(on_action);
    let dismiss = Rc::clone(on_action);
    ConfirmKeys::new(
        REVIEW_STACK_KEYS_ID,
        None,
        Rc::new(move |_, cx| cancel(ReviewAction::SetStackModal(false), cx)),
        move |focus| {
            modal_around(content)
                .focus(focus)
                .priority(1)
                .dismiss_outside(move |_, _, cx| dismiss(ReviewAction::SetStackModal(false), cx))
                .show()
        },
    )
    .into_any_element()
}

fn analysis_body(props: &ReviewSide<'_>, on_action: &ReviewHandler) -> Div {
    let body = layout::column(layout::LOOSE).p_3().children(props.notes.map(review_notes_block));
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
    body.children(ownership_section(props.ownership))
}

fn pending_editor(
    index: usize,
    edit: &PendingEdit<'_>,
    busy: bool,
    on_action: &ReviewHandler,
) -> Div {
    draft_editor(
        DraftEditor {
            field: review_pending_field_id(index).into(),
            save_id: review_pending_save_id(index).into(),
            cancel_id: review_pending_cancel_id(index).into(),
            placeholder: copy::REVIEW_PENDING_EDIT_PLACEHOLDER.as_str().into(),
            save_label: copy::REVIEW_PENDING_EDIT_SAVE.as_str().into(),
            cancel_label: copy::CANCEL.into(),
            buffer: edit.buffer,
            height_px: theme::REVIEW_PENDING_EDIT_HEIGHT_PX,
            blocked: edit.blocked.map(Into::into),
            busy,
            readonly: false,
            autofocus: true,
            type_text: ReviewAction::TypeDraftEdit,
            save: ReviewAction::SaveDraftComment,
            cancel: ReviewAction::CancelDraftEdit,
            dismiss: Some(ReviewAction::DismissDraftEdit),
            extra: None,
        },
        on_action,
    )
}

fn pending_actions(
    index: usize,
    row: &PendingRow,
    enabled: bool,
    on_action: &ReviewHandler,
) -> Div {
    let on_file = row.stale.then(|| {
        let label = match row.on_file {
            true => copy::REVIEW_PENDING_NOT_ON_FILE,
            false => copy::REVIEW_PENDING_SEND_ON_FILE,
        };
        button(
            ButtonKind::Secondary,
            review_pending_on_file_id(index),
            label,
            action_press_if(enabled, on_action, ReviewAction::ToggleDraftOnFile(index)),
        )
    });
    layout::row(layout::NORMAL)
        .children(on_file)
        .child(button(
            ButtonKind::Secondary,
            review_pending_edit_id(index),
            copy::REVIEW_PENDING_EDIT.as_str(),
            action_press_if(enabled, on_action, ReviewAction::BeginDraftEdit(index)),
        ))
        .child(button(
            ButtonKind::Danger,
            review_pending_delete_id(index),
            copy::REVIEW_PENDING_DELETE.as_str(),
            action_press_if(enabled, on_action, ReviewAction::DeleteDraftComment(index)),
        ))
}

pub(super) fn pending_badge(row: &PendingRow) -> Option<impl IntoElement> {
    let (label, tone) = match (row.stale, row.on_file) {
        (false, _) => return None,
        (true, false) => (copy::REVIEW_PENDING_STALE, BadgeTone::Warning),
        (true, true) => (copy::REVIEW_PENDING_ON_FILE, BadgeTone::Info),
    };
    Some(badge(label, tone))
}

fn pending_heading(row: &PendingRow) -> Div {
    side_card().gap_2().p_2().child(
        layout::inline(layout::NORMAL)
            .child(layout::flexible().truncate().child(row.location.clone()))
            .children(pending_badge(row)),
    )
}

pub(super) fn pending_preview(index: usize, row: &PendingRow) -> Div {
    pending_heading(row).child(plain_comment_body(review_pending_body_id(index), &row.body))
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
    let card = pending_heading(row);
    match editing {
        Some(edit) => {
            card.child(pending_editor(index, edit, props.pending_controls.busy, on_action))
        }
        None => pending_preview(index, row).child(pending_actions(index, row, enabled, on_action)),
    }
}

fn pending_footer(props: &ReviewSide<'_>, on_action: &ReviewHandler) -> Div {
    let palette = theme::palette();
    let controls = &props.pending_controls;
    let discard = (!props.pending.is_empty()).then(|| {
        button(
            ButtonKind::Danger,
            REVIEW_DISCARD_ID,
            controls.discard_label(),
            action_press_if(
                controls.discardable,
                on_action,
                ReviewAction::RecoverDraft(DraftRecoveryAction::Discard),
            ),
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
        .child(
            muted_text(copy::review_pending_count(props.pending.len()))
                .id(REVIEW_DRAFTS_ID)
                .hint(copy::REVIEW_DRAFTS_HINT.as_str()),
        )
        .child(div().flex().flex_wrap().items_center().justify_end().gap_2().children(discard))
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
        action_press_if(!controls.busy, on_action, ReviewAction::RecoverDraft(action)),
    )
}

fn recovery_panel(controls: &PendingControls, on_action: &ReviewHandler) -> Option<Div> {
    let (notice, actions): (&str, &[DraftRecoveryAction]) = match controls.recovery? {
        DraftRecovery::Unconfirmed => (
            copy::REVIEW_PENDING_UNCONFIRMED.as_str(),
            &[
                DraftRecoveryAction::Reconcile,
                DraftRecoveryAction::Confirm,
                DraftRecoveryAction::Reopen,
                DraftRecoveryAction::Discard,
            ],
        ),
        DraftRecovery::Interrupted => (
            copy::REVIEW_PENDING_INTERRUPTED.as_str(),
            &[DraftRecoveryAction::Reconcile, DraftRecoveryAction::Discard],
        ),
    };
    Some(
        layout::column(layout::NORMAL).child(div().type_primary().child(notice)).child(
            layout::wrap(layout::NORMAL).children(
                actions
                    .iter()
                    .enumerate()
                    .map(|(index, action)| recovery_button(index, *action, controls, on_action)),
            ),
        ),
    )
}

fn pending_body(props: &ReviewSide<'_>, on_action: &ReviewHandler) -> Div {
    let body = layout::column(layout::LOOSE).p_3();
    let line = match props.pending_phase {
        DraftPhase::Loading => {
            return super::provider_review::skeleton_column(theme::REVIEW_SKELETON_SIDE_LINES);
        }
        DraftPhase::Unlinked | DraftPhase::Failed => copy::REVIEW_PENDING_EMPTY,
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
    overview: AnyElement,
    on_action: &ReviewHandler,
) -> Div {
    let scroller = || div().flex_1().min_h_0().scroll_y(REVIEW_SIDE_BODY_ID);
    let content = match props.tab {
        ReviewSideTab::Overview => div().flex_1().min_h_0().child(overview).into_any_element(),
        ReviewSideTab::Commits => review_commits(&props.commits, on_action).into_any_element(),
        ReviewSideTab::Threads => v_flex()
            .flex_1()
            .min_h_0()
            .child(thread_toolbar(props, on_action))
            .child(threads_list(props, on_action))
            .into_any_element(),
        ReviewSideTab::Checks => scroller().child(checks_body(props, on_action)).into_any_element(),
        ReviewSideTab::Pending => {
            scroller().child(pending_body(props, on_action)).into_any_element()
        }
        ReviewSideTab::Analysis => {
            scroller().child(analysis_body(props, on_action)).into_any_element()
        }
    };
    let on_runs: ActionHandler<ReviewRunsIntent> = {
        let handler = on_action.clone();
        Rc::new(move |intent, cx| handler(ReviewAction::Runs(intent), cx))
    };
    let open_run = open_run_control(props.runs, &on_runs)
        .map(|control| div().flex().flex_none().justify_end().px_3().py_1().child(control));
    super::provider_review::pane(width)
        .debug_selector(|| REVIEW_SIDE_SELECTOR.to_owned())
        .children(open_run)
        .child(tab_bar(props, on_action))
        .child(content)
        .children((props.tab == ReviewSideTab::Pending).then(|| pending_footer(props, on_action)))
}
