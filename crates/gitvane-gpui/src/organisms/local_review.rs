use gpui::prelude::*;
use gpui::{AnyElement, Div, SharedString, Stateful, div, px};

use super::provider_review::{
    ReviewGutters, action_button as header_action, action_group, grouped_actions, loading_panes,
    pane, review_frame, review_header, skeleton_column, status_bar, unavailable_body,
};
use crate::atoms::{
    ActionHandler, BadgeTone, ButtonKind, ClickHandler, IconName, SurfaceVariant, action_click,
    badge, button, edit_action, muted_text, press, press_if, pressable, section_title, surface,
    text_action, text_input,
};
use crate::copy;
use crate::element_ids::{
    LOCAL_REVIEW_ADVANCE_ID, LOCAL_REVIEW_CANCEL_AGENT_ID, LOCAL_REVIEW_CHECK_SELECTOR,
    LOCAL_REVIEW_MERGE_CONFIRMATION, LOCAL_REVIEW_MERGE_ID, LOCAL_REVIEW_META_SELECTOR,
    LOCAL_REVIEW_REVISE_ID, LOCAL_REVIEW_RUN_CHECKS_ID, LOCAL_REVIEW_SEND_REPLY_ID,
    LOCAL_REVIEW_SQUASH_ID, LOCAL_REVIEW_TAB_AGENT_ID, LOCAL_REVIEW_TAB_CHECKS_ID,
    LOCAL_REVIEW_TAB_COMMENTS_ID, REVIEW_SELECT_FILE_SELECTOR, REVIEW_SIDE_SELECTOR,
    REVIEW_TREE_SELECTOR, local_review_accept_id, local_review_check_row_id,
    local_review_comment_body_id, local_review_field_id, local_review_file_id,
    local_review_reject_id, local_review_resolve_id, local_review_suggestion_body_id,
    local_review_thread_id,
};
use crate::model::{
    AgentReviewDigest, AgentSuggestionRow, CheckRowView, CheckSeverity, LocalReviewAction,
    LocalReviewField, LocalReviewTab, LocalReviewView, MergeChoice, ReviewAvailability,
    ThreadCommentView, ThreadView,
};
use crate::molecules::{
    CentreTabView, RowContext, centre_tab, empty_state, file_selector, labeled_input,
    plain_comment_body, tab_track,
};
use crate::organisms::discard_confirmation;
use crate::theme;
use gpui_base::v_flex;

pub type LocalReviewHandler = ActionHandler<LocalReviewAction>;

fn comment(thread: usize, position: usize, view: &ThreadCommentView) -> Div {
    v_flex()
        .child(muted_text(SharedString::from(view.author.clone())))
        .child(plain_comment_body(local_review_comment_body_id(thread, position), &view.body))
}

fn thread(index: usize, view: &ThreadView, on_action: &LocalReviewHandler) -> Div {
    let resolve_label = if view.resolved { copy::REOPEN } else { copy::LOCAL_REVIEW_RESOLVE };
    let id = local_review_thread_id(index);
    let selector_id = id.clone();
    v_flex()
        .gap_1()
        .py_1()
        .when(view.selected, |row| row.bg(theme::palette().accent_bg.rgba()))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    pressable(
                        div().child(SharedString::from(view.location.clone())),
                        id,
                        press(action_click(
                            on_action,
                            LocalReviewAction::SelectThread(view.id.clone()),
                        )),
                    )
                    .debug_selector(move || selector_id.to_string()),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .children(
                            view.resolved.then(|| muted_text(copy::LOCAL_REVIEW_RESOLVED_TAG)),
                        )
                        .child({
                            let resolve_id = local_review_resolve_id(index);
                            let selector_id = resolve_id.clone();
                            text_action(
                                resolve_id,
                                resolve_label,
                                press(action_click(
                                    on_action,
                                    LocalReviewAction::ToggleResolved(view.id.clone()),
                                )),
                            )
                            .debug_selector(move || selector_id.to_string())
                        }),
                ),
        )
        .children(
            view.comments.iter().enumerate().map(|(position, view)| comment(index, position, view)),
        )
}

fn confirmation(choice: MergeChoice, subject: &str, on_action: &LocalReviewHandler) -> Div {
    let (title, warning, label) = match choice {
        MergeChoice::Merge => (
            copy::LOCAL_REVIEW_MERGE_TITLE,
            copy::LOCAL_REVIEW_MERGE_WARNING,
            copy::LOCAL_REVIEW_MERGE,
        ),
        MergeChoice::Squash => (
            copy::LOCAL_REVIEW_SQUASH_TITLE,
            copy::LOCAL_REVIEW_SQUASH_WARNING,
            copy::LOCAL_REVIEW_SQUASH,
        ),
    };
    discard_confirmation(
        LOCAL_REVIEW_MERGE_CONFIRMATION,
        title,
        subject,
        warning,
        label,
        Box::new(action_click(on_action, LocalReviewAction::ConfirmMerge)) as ClickHandler,
        Box::new(action_click(on_action, LocalReviewAction::CancelMerge)) as ClickHandler,
    )
}

fn field(
    view: &LocalReviewView<'_>,
    index: usize,
    field: LocalReviewField,
    on_action: &LocalReviewHandler,
) -> Div {
    let text = match field {
        LocalReviewField::Head => view.head,
        LocalReviewField::Target => view.target,
        LocalReviewField::Reply => view.reply,
    };
    let input = text_input(
        local_review_field_id(index),
        text,
        field.placeholder(),
        edit_action(on_action, move |text| LocalReviewAction::Edit(field, text)),
    );
    let input = if field == LocalReviewField::Reply {
        input.on_enter_action(on_action, LocalReviewAction::SendReply)
    } else {
        input
    };
    labeled_input(field.label(), input)
}

fn suggestion(
    index: usize,
    row: &AgentSuggestionRow,
    busy: bool,
    on_action: &LocalReviewHandler,
) -> Div {
    let accept_id = local_review_accept_id(index);
    let reject_id = local_review_reject_id(index);
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .py_1()
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(muted_text(SharedString::from(format!(
                    "{}{}{}",
                    row.file_path,
                    copy::LOCAL_REVIEW_LINE_SEPARATOR,
                    row.line
                ))))
                .child(plain_comment_body(local_review_suggestion_body_id(index), &row.body))
                .children(row.replacement.as_ref().map(|replacement| {
                    muted_text(SharedString::from(format!(
                        "{}{}",
                        copy::LOCAL_REVIEW_AGENT_REPLACEMENT_PREFIX,
                        replacement
                    )))
                })),
        )
        .child(
            button_row(
                vec![
                    (
                        accept_id,
                        copy::LOCAL_REVIEW_ACCEPT,
                        LocalReviewAction::SettleSuggestion(row.id.clone(), true),
                    ),
                    (
                        reject_id,
                        copy::LOCAL_REVIEW_REJECT,
                        LocalReviewAction::SettleSuggestion(row.id.clone(), false),
                    ),
                ],
                busy,
                on_action,
            )
            .flex_shrink_0(),
        )
}

fn agent_review(
    digest: Option<&AgentReviewDigest>,
    busy: bool,
    on_action: &LocalReviewHandler,
) -> Div {
    let body = match digest {
        None => div().child(muted_text(copy::LOCAL_REVIEW_AGENT_EMPTY)),
        Some(digest) => v_flex()
            .child(muted_text(SharedString::from(format!(
                "{}{}",
                copy::LOCAL_REVIEW_AGENT_API_PREFIX,
                digest.api_audit
            ))))
            .child(muted_text(SharedString::from(format!(
                "{}{}",
                copy::LOCAL_REVIEW_AGENT_DEPENDENCY_PREFIX,
                digest.dependency_audit
            ))))
            .children(
                digest
                    .suggestions
                    .is_empty()
                    .then(|| muted_text(copy::LOCAL_REVIEW_AGENT_NO_SUGGESTIONS)),
            )
            .children(
                digest
                    .suggestions
                    .iter()
                    .enumerate()
                    .map(|(index, row)| suggestion(index, row, busy, on_action)),
            ),
    };
    v_flex().child(section_title(copy::LOCAL_REVIEW_AGENT_TITLE)).child(body)
}

fn agent_history(history: &[String]) -> Div {
    v_flex()
        .children(
            (!history.is_empty()).then(|| section_title(copy::LOCAL_REVIEW_AGENT_HISTORY_TITLE)),
        )
        .children(history.iter().map(|row| muted_text(SharedString::from(row.clone()))))
}

type ActionButton = (SharedString, &'static str, LocalReviewAction);

fn button_row(buttons: Vec<ActionButton>, busy: bool, on_action: &LocalReviewHandler) -> Div {
    div().flex().items_center().gap_2().children(buttons.into_iter().map(|(id, label, action)| {
        let enabled = !busy || matches!(action, LocalReviewAction::CancelAgentRun);
        let selector = id.clone();
        button(ButtonKind::Secondary, id, label, press_if(enabled, action_click(on_action, action)))
            .debug_selector(move || selector.to_string())
    }))
}

fn send_reply_button() -> ActionButton {
    (LOCAL_REVIEW_SEND_REPLY_ID.into(), copy::LOCAL_REVIEW_SEND_REPLY, LocalReviewAction::SendReply)
}

fn severity_tone(severity: CheckSeverity) -> BadgeTone {
    match severity {
        CheckSeverity::Passed => BadgeTone::Success,
        CheckSeverity::Caution => BadgeTone::Warning,
        CheckSeverity::Failed => BadgeTone::Danger,
    }
}

fn tab_id(tab: LocalReviewTab) -> &'static str {
    match tab {
        LocalReviewTab::Comments => LOCAL_REVIEW_TAB_COMMENTS_ID,
        LocalReviewTab::Agent => LOCAL_REVIEW_TAB_AGENT_ID,
        LocalReviewTab::Checks => LOCAL_REVIEW_TAB_CHECKS_ID,
    }
}

fn check_rows(checks: &[CheckRowView]) -> Div {
    v_flex().gap_1().children(checks.iter().enumerate().map(|(index, check)| {
        let id = local_review_check_row_id(index);
        div()
            .debug_selector(move || id.to_string())
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .child(div().min_w_0().child(SharedString::from(check.name.clone())))
            .child(badge(check.status.clone(), severity_tone(check.severity)))
    }))
}

fn checks(view: &LocalReviewView<'_>) -> Div {
    v_flex()
        .gap_1()
        .child(
            div()
                .debug_selector(|| LOCAL_REVIEW_CHECK_SELECTOR.to_owned())
                .child(muted_text(SharedString::from(view.check_line.clone()))),
        )
        .child(check_rows(&view.checks))
}

fn comments(view: &LocalReviewView<'_>, on_action: &LocalReviewHandler) -> Div {
    v_flex()
        .gap_1()
        .child(section_title(copy::LOCAL_REVIEW_THREADS_TITLE))
        .children(view.threads.is_empty().then(|| muted_text(copy::LOCAL_REVIEW_THREADS_EMPTY)))
        .children(
            view.threads.iter().enumerate().map(|(index, view)| thread(index, view, on_action)),
        )
        .child(field(view, 2, LocalReviewField::Reply, on_action))
        .child(button_row(vec![send_reply_button()], view.busy, on_action))
}

fn tab_count(view: &LocalReviewView<'_>, tab: LocalReviewTab) -> Option<usize> {
    match tab {
        LocalReviewTab::Comments => Some(view.threads.len()),
        LocalReviewTab::Agent => view.agent.map(|digest| digest.suggestions.len()),
        LocalReviewTab::Checks => Some(view.checks.len()),
    }
}

fn tabs(view: &LocalReviewView<'_>, on_action: &LocalReviewHandler) -> Div {
    tab_track(
        LocalReviewTab::ORDERED
            .into_iter()
            .map(|tab| {
                centre_tab(
                    &CentreTabView {
                        id: tab_id(tab),
                        label: tab.label(),
                        count: tab_count(view, tab),
                        tone: None,
                        selected: view.tab == tab,
                    },
                    action_click(on_action, LocalReviewAction::SelectTab(tab)),
                )
                .into_any_element()
            })
            .collect::<Vec<AnyElement>>(),
    )
}

fn tab_body(view: &LocalReviewView<'_>, on_action: &LocalReviewHandler) -> Div {
    match view.tab {
        LocalReviewTab::Comments => comments(view, on_action),
        LocalReviewTab::Agent => v_flex()
            .child(agent_review(view.agent, view.busy, on_action))
            .child(agent_history(view.history)),
        LocalReviewTab::Checks => checks(view),
    }
}

fn gate(
    view: Option<&LocalReviewView<'_>>,
    label: &'static str,
    busy_allowed: bool,
) -> (bool, &'static str) {
    match view {
        None => (false, copy::REVIEW_LOADING),
        Some(view) if view.busy && !busy_allowed => (false, copy::LOCAL_REVIEW_BUSY),
        Some(_) => (true, label),
    }
}

fn header_button(
    view: Option<&LocalReviewView<'_>>,
    (id, glyph, label): (&'static str, IconName, &'static str),
    action: LocalReviewAction,
    on_action: &LocalReviewHandler,
) -> AnyElement {
    header_action(id, glyph, label, gate(view, label, false), action_click(on_action, action))
}

fn agent_button(view: Option<&LocalReviewView<'_>>, on_action: &LocalReviewHandler) -> AnyElement {
    if view.is_some_and(|view| view.agent_running) {
        header_action(
            LOCAL_REVIEW_CANCEL_AGENT_ID,
            IconName::X,
            copy::LOCAL_REVIEW_CANCEL_AGENT,
            gate(view, copy::LOCAL_REVIEW_CANCEL_AGENT, true),
            action_click(on_action, LocalReviewAction::CancelAgentRun),
        )
    } else {
        header_button(
            view,
            (LOCAL_REVIEW_REVISE_ID, IconName::Bot, copy::LOCAL_REVIEW_REVISE),
            LocalReviewAction::ReviseWithAgent,
            on_action,
        )
    }
}

fn actions(view: Option<&LocalReviewView<'_>>, on_action: &LocalReviewHandler) -> Div {
    grouped_actions([
        action_group([header_button(
            view,
            (LOCAL_REVIEW_ADVANCE_ID, IconName::ChevronsRight, copy::LOCAL_REVIEW_ADVANCE),
            LocalReviewAction::AdvanceHead,
            on_action,
        )]),
        action_group([
            header_button(
                view,
                (LOCAL_REVIEW_RUN_CHECKS_ID, IconName::CheckCheck, copy::LOCAL_REVIEW_RUN_CHECKS),
                LocalReviewAction::RunChecks,
                on_action,
            ),
            header_button(
                view,
                (LOCAL_REVIEW_MERGE_ID, IconName::GitMerge, copy::LOCAL_REVIEW_MERGE),
                LocalReviewAction::Ask(MergeChoice::Merge),
                on_action,
            ),
            header_button(
                view,
                (LOCAL_REVIEW_SQUASH_ID, IconName::Layers, copy::LOCAL_REVIEW_SQUASH),
                LocalReviewAction::Ask(MergeChoice::Squash),
                on_action,
            ),
        ]),
        action_group([agent_button(view, on_action)]),
    ])
}

fn header(view: Option<&LocalReviewView<'_>>, on_action: &LocalReviewHandler) -> Div {
    let title = match view {
        Some(view) => SharedString::from(view.header.clone()),
        None => SharedString::from(copy::REVIEW_LOADING),
    };
    let pills = div()
        .flex()
        .flex_none()
        .items_center()
        .gap_2()
        .children(view.map(|view| badge(view.meta.state, BadgeTone::Neutral)));
    let meta = div()
        .debug_selector(|| LOCAL_REVIEW_META_SELECTOR.to_owned())
        .flex()
        .items_center()
        .gap_3()
        .h(px(theme::REVIEW_HEADER_META_HEIGHT_PX))
        .children(view.map(|view| {
            muted_text(SharedString::from(format!(
                "{}{}{}",
                view.meta.base,
                copy::LOCAL_REVIEW_OID_ARROW,
                view.meta.head
            )))
        }));
    review_header(
        title,
        action_click(on_action, LocalReviewAction::Close),
        pills,
        actions(view, on_action),
        meta,
    )
}

fn tree(
    view: &LocalReviewView<'_>,
    width: f32,
    on_action: &LocalReviewHandler,
    on_file_context: &RowContext,
) -> Div {
    pane(width)
        .debug_selector(|| REVIEW_TREE_SELECTOR.to_owned())
        .gap_1()
        .p_3()
        .child(section_title(copy::LOCAL_REVIEW_FILES_TITLE))
        .children(
            view.files
                .as_ref()
                .is_some_and(Vec::is_empty)
                .then(|| muted_text(copy::LOCAL_REVIEW_FILES_EMPTY)),
        )
        .children(view.files.is_none().then(|| skeleton_column(theme::REVIEW_SKELETON_FILES)))
        .children(view.files.as_ref().filter(|titles| !titles.is_empty()).map(|titles| {
            file_selector(
                titles.iter(),
                view.selected_file,
                local_review_file_id,
                LocalReviewAction::SelectFile,
                on_action,
                Some(on_file_context),
            )
        }))
}

fn side(view: &LocalReviewView<'_>, width: f32, on_action: &LocalReviewHandler) -> Stateful<Div> {
    pane(width)
        .id(REVIEW_SIDE_SELECTOR)
        .debug_selector(|| REVIEW_SIDE_SELECTOR.to_owned())
        .overflow_y_scroll()
        .gap_3()
        .p_3()
        .children(view.pending.map(|choice| confirmation(choice, &view.header, on_action)))
        .child(field(view, 0, LocalReviewField::Head, on_action))
        .child(field(view, 1, LocalReviewField::Target, on_action))
        .child(tabs(view, on_action))
        .child(tab_body(view, on_action))
}

fn centre(diff: Option<Div>) -> Div {
    let column =
        surface(SurfaceVariant::Island).flex_1().min_w(px(theme::COLUMN_MIN_WIDTH_PX)).min_h_0();
    match diff {
        Some(diff) => column.child(diff.flex_1().min_h_0()),
        None => column
            .child(empty_state(copy::REVIEW_SELECT_FILE, None, REVIEW_SELECT_FILE_SELECTOR).p_3()),
    }
}

fn status(props: &LocalReviewWorkspace<'_>) -> SharedString {
    match (props.availability, props.view) {
        (ReviewAvailability::Unavailable, _) => SharedString::from(copy::REVIEW_STATUS_UNAVAILABLE),
        (ReviewAvailability::Ready, Some(view)) => SharedString::from(view.check_line.clone()),
        _ => SharedString::from(copy::REVIEW_LOADING),
    }
}

pub struct LocalReviewWorkspace<'a> {
    pub view: Option<&'a LocalReviewView<'a>>,
    pub availability: ReviewAvailability,
    pub tree_width: f32,
    pub side_width: f32,
    pub diff: Option<Div>,
    pub diff_focused: bool,
}

pub fn local_review_workspace(
    props: LocalReviewWorkspace<'_>,
    gutters: ReviewGutters,
    on_action: &LocalReviewHandler,
    on_file_context: &RowContext,
) -> Div {
    let status = status(&props);
    let active = props.availability == ReviewAvailability::Loading
        || props.view.is_some_and(|view| view.busy);
    let header = header(props.view, on_action);
    let body = match (props.availability, props.view) {
        (ReviewAvailability::Unavailable, _) => unavailable_body(),
        (_, Some(_)) if props.diff_focused => {
            div().flex().flex_1().min_h_0().child(centre(props.diff))
        }
        (_, Some(view)) => div()
            .flex()
            .flex_1()
            .min_h_0()
            .py(px(theme::ISLAND_GAP_PX))
            .child(tree(view, props.tree_width, on_action, on_file_context))
            .child(gutters.tree)
            .child(centre(props.diff))
            .child(gutters.side)
            .child(side(view, props.side_width, on_action)),
        (_, None) => loading_panes(props.tree_width, props.side_width, gutters),
    };
    review_frame(header, active, body, status_bar(status))
}
