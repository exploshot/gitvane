use gpui::prelude::*;
use gpui::{AnyElement, Div, SharedString, div, rgb};

use crate::atoms::{
    ActionHandler, BadgeTone, ClickHandler, action_button, action_click, badge, muted_text,
    pressable, section_title, text_action,
};
use crate::copy;
use crate::element_ids::{
    LOCAL_REVIEW_ADVANCE_ID, LOCAL_REVIEW_CANCEL_AGENT_ID, LOCAL_REVIEW_CHECK_SELECTOR,
    LOCAL_REVIEW_CLOSE_ID, LOCAL_REVIEW_LAYOUT_ID, LOCAL_REVIEW_MERGE_CONFIRMATION,
    LOCAL_REVIEW_MERGE_ID, LOCAL_REVIEW_META_SELECTOR, LOCAL_REVIEW_PANEL_SELECTOR,
    LOCAL_REVIEW_REVISE_ID, LOCAL_REVIEW_RUN_CHECKS_ID, LOCAL_REVIEW_SEND_REPLY_ID,
    LOCAL_REVIEW_SQUASH_ID, LOCAL_REVIEW_TAB_AGENT_ID, LOCAL_REVIEW_TAB_CHECKS_ID,
    LOCAL_REVIEW_TAB_COMMENTS_ID, LOCAL_REVIEW_TAB_FILES_ID, local_review_accept_id,
    local_review_check_row_id, local_review_field_id, local_review_file_id, local_review_reject_id,
    local_review_resolve_id, local_review_thread_id,
};
use crate::model::{
    AgentReviewDigest, AgentSuggestionRow, CheckRowView, CheckSeverity, LocalReviewAction,
    LocalReviewField, LocalReviewMeta, LocalReviewTab, LocalReviewView, MergeChoice,
    ThreadCommentView, ThreadView,
};
use crate::molecules::{
    CentreTabView, FIELD_MIN_HEIGHT_PX, RowContext, centre_tab, file_selector, labeled_input,
    panel_frame, tab_track,
};
use crate::organisms::discard_confirmation;
use crate::theme;

pub type LocalReviewHandler = ActionHandler<LocalReviewAction>;

fn comment(view: &ThreadCommentView) -> Div {
    div()
        .flex()
        .flex_col()
        .child(muted_text(SharedString::from(view.author.clone())))
        .child(div().child(SharedString::from(view.body.clone())))
}

fn thread(index: usize, view: &ThreadView, on_action: &LocalReviewHandler) -> Div {
    let resolve_label = if view.resolved { copy::REOPEN } else { copy::LOCAL_REVIEW_RESOLVE };
    let id = local_review_thread_id(index);
    let selector_id = id.clone();
    div()
        .flex()
        .flex_col()
        .gap_1()
        .py_1()
        .when(view.selected, |row| row.bg(rgb(theme::palette().surface_raised)))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    pressable(
                        div().child(SharedString::from(view.location.clone())),
                        id,
                        true,
                        action_click(on_action, LocalReviewAction::SelectThread(view.id.clone())),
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
                                true,
                                action_click(
                                    on_action,
                                    LocalReviewAction::ToggleResolved(view.id.clone()),
                                ),
                            )
                            .debug_selector(move || selector_id.to_string())
                        }),
                ),
        )
        .children(view.comments.iter().map(comment))
}

fn files(
    view: &LocalReviewView<'_>,
    on_action: &LocalReviewHandler,
    on_file_context: &RowContext,
) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(section_title(copy::LOCAL_REVIEW_FILES_TITLE))
                .child(
                    text_action(
                        LOCAL_REVIEW_LAYOUT_ID,
                        view.layout.other().label(),
                        true,
                        action_click(on_action, LocalReviewAction::SetLayout(view.layout.other())),
                    )
                    .debug_selector(|| LOCAL_REVIEW_LAYOUT_ID.to_owned()),
                ),
        )
        .children(
            view.files
                .as_ref()
                .is_some_and(Vec::is_empty)
                .then(|| muted_text(copy::LOCAL_REVIEW_FILES_EMPTY)),
        )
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
    labeled_input(
        local_review_field_id(index),
        field.label(),
        text,
        field.placeholder(),
        view.focused == Some(field),
        FIELD_MIN_HEIGHT_PX,
        action_click(on_action, LocalReviewAction::Focus(field)),
    )
}

fn suggestion(
    index: usize,
    row: &AgentSuggestionRow,
    busy: bool,
    on_action: &LocalReviewHandler,
) -> Div {
    let accept_id = local_review_accept_id(index);
    let reject_id = local_review_reject_id(index);
    let accept_selector = accept_id.clone();
    let reject_selector = reject_id.clone();
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .py_1()
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(muted_text(SharedString::from(format!(
                    "{}{}{}",
                    row.file_path,
                    copy::LOCAL_REVIEW_LINE_SEPARATOR,
                    row.line
                ))))
                .child(div().child(SharedString::from(row.body.clone())))
                .children(row.replacement.as_ref().map(|replacement| {
                    muted_text(SharedString::from(format!(
                        "{}{}",
                        copy::LOCAL_REVIEW_AGENT_REPLACEMENT_PREFIX,
                        replacement
                    )))
                })),
        )
        .child(
            div()
                .flex()
                .flex_shrink_0()
                .gap_2()
                .child(
                    action_button(
                        accept_id,
                        copy::LOCAL_REVIEW_ACCEPT,
                        !busy,
                        action_click(
                            on_action,
                            LocalReviewAction::SettleSuggestion(row.id.clone(), true),
                        ),
                    )
                    .debug_selector(move || accept_selector.to_string()),
                )
                .child(
                    action_button(
                        reject_id,
                        copy::LOCAL_REVIEW_REJECT,
                        !busy,
                        action_click(
                            on_action,
                            LocalReviewAction::SettleSuggestion(row.id.clone(), false),
                        ),
                    )
                    .debug_selector(move || reject_selector.to_string()),
                ),
        )
}

fn agent_review(
    digest: Option<&AgentReviewDigest>,
    busy: bool,
    on_action: &LocalReviewHandler,
) -> Div {
    let body = match digest {
        None => div().child(muted_text(copy::LOCAL_REVIEW_AGENT_EMPTY)),
        Some(digest) => div()
            .flex()
            .flex_col()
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
    div().flex().flex_col().child(section_title(copy::LOCAL_REVIEW_AGENT_TITLE)).child(body)
}

fn agent_history(history: &[String]) -> Div {
    div()
        .flex()
        .flex_col()
        .children(
            (!history.is_empty()).then(|| section_title(copy::LOCAL_REVIEW_AGENT_HISTORY_TITLE)),
        )
        .children(history.iter().map(|row| muted_text(SharedString::from(row.clone()))))
}

type ActionButton = (&'static str, &'static str, LocalReviewAction);

fn button_row(buttons: Vec<ActionButton>, busy: bool, on_action: &LocalReviewHandler) -> Div {
    div().flex().items_center().gap_2().children(buttons.into_iter().map(|(id, label, action)| {
        let enabled = !busy || matches!(action, LocalReviewAction::CancelAgentRun);
        action_button(id, label, enabled, action_click(on_action, action))
            .debug_selector(|| id.to_owned())
    }))
}

fn agent_button(agent_running: bool) -> ActionButton {
    if agent_running {
        (
            LOCAL_REVIEW_CANCEL_AGENT_ID,
            copy::LOCAL_REVIEW_CANCEL_AGENT,
            LocalReviewAction::CancelAgentRun,
        )
    } else {
        (LOCAL_REVIEW_REVISE_ID, copy::LOCAL_REVIEW_REVISE, LocalReviewAction::ReviseWithAgent)
    }
}

fn advance_button() -> ActionButton {
    (LOCAL_REVIEW_ADVANCE_ID, copy::LOCAL_REVIEW_ADVANCE, LocalReviewAction::AdvanceHead)
}

fn check_buttons() -> Vec<ActionButton> {
    vec![
        (LOCAL_REVIEW_RUN_CHECKS_ID, copy::LOCAL_REVIEW_RUN_CHECKS, LocalReviewAction::RunChecks),
        (
            LOCAL_REVIEW_MERGE_ID,
            copy::LOCAL_REVIEW_MERGE,
            LocalReviewAction::Ask(MergeChoice::Merge),
        ),
        (
            LOCAL_REVIEW_SQUASH_ID,
            copy::LOCAL_REVIEW_SQUASH,
            LocalReviewAction::Ask(MergeChoice::Squash),
        ),
    ]
}

fn meta_line(meta: &LocalReviewMeta) -> Div {
    div()
        .debug_selector(|| LOCAL_REVIEW_META_SELECTOR.to_owned())
        .flex()
        .items_center()
        .gap_2()
        .child(muted_text(SharedString::from(format!(
            "{}{}{}",
            meta.base,
            copy::LOCAL_REVIEW_OID_ARROW,
            meta.head
        ))))
        .child(badge(meta.state, BadgeTone::Neutral))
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
        LocalReviewTab::Files => LOCAL_REVIEW_TAB_FILES_ID,
        LocalReviewTab::Comments => LOCAL_REVIEW_TAB_COMMENTS_ID,
        LocalReviewTab::Agent => LOCAL_REVIEW_TAB_AGENT_ID,
        LocalReviewTab::Checks => LOCAL_REVIEW_TAB_CHECKS_ID,
    }
}

fn check_rows(checks: &[CheckRowView]) -> Div {
    div().flex().flex_col().gap_1().children(checks.iter().enumerate().map(|(index, check)| {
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

fn checks(view: &LocalReviewView<'_>, on_action: &LocalReviewHandler) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .debug_selector(|| LOCAL_REVIEW_CHECK_SELECTOR.to_owned())
                .child(muted_text(SharedString::from(view.check_line.clone()))),
        )
        .child(check_rows(&view.checks))
        .child(button_row(check_buttons(), view.busy, on_action))
}

fn comments(view: &LocalReviewView<'_>, on_action: &LocalReviewHandler) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(section_title(copy::LOCAL_REVIEW_THREADS_TITLE))
        .children(view.threads.is_empty().then(|| muted_text(copy::LOCAL_REVIEW_THREADS_EMPTY)))
        .children(
            view.threads.iter().enumerate().map(|(index, view)| thread(index, view, on_action)),
        )
        .child(field(view, 2, LocalReviewField::Reply, on_action))
        .child(
            action_button(
                LOCAL_REVIEW_SEND_REPLY_ID,
                copy::LOCAL_REVIEW_SEND_REPLY,
                !view.busy,
                action_click(on_action, LocalReviewAction::SendReply),
            )
            .debug_selector(|| LOCAL_REVIEW_SEND_REPLY_ID.to_owned()),
        )
}

fn tab_count(view: &LocalReviewView<'_>, tab: LocalReviewTab) -> Option<usize> {
    match tab {
        LocalReviewTab::Files => view.files.as_ref().map(Vec::len),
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
                        selected: view.tab == tab,
                    },
                    action_click(on_action, LocalReviewAction::SelectTab(tab)),
                )
                .into_any_element()
            })
            .collect::<Vec<AnyElement>>(),
    )
}

fn tab_body(
    view: &LocalReviewView<'_>,
    on_action: &LocalReviewHandler,
    on_file_context: &RowContext,
) -> Div {
    match view.tab {
        LocalReviewTab::Files => files(view, on_action, on_file_context),
        LocalReviewTab::Comments => comments(view, on_action),
        LocalReviewTab::Agent => div()
            .flex()
            .flex_col()
            .child(button_row(vec![agent_button(view.agent_running)], view.busy, on_action))
            .child(agent_review(view.agent, view.busy, on_action))
            .child(agent_history(view.history)),
        LocalReviewTab::Checks => checks(view, on_action),
    }
}

pub fn local_review_panel(
    view: &LocalReviewView<'_>,
    on_action: &LocalReviewHandler,
    on_file_context: &RowContext,
) -> Div {
    panel_frame(LOCAL_REVIEW_PANEL_SELECTOR)
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(section_title(SharedString::from(view.header.clone())))
                .child(
                    action_button(
                        LOCAL_REVIEW_CLOSE_ID,
                        copy::LOCAL_REVIEW_CLOSE,
                        true,
                        action_click(on_action, LocalReviewAction::Close),
                    )
                    .debug_selector(|| LOCAL_REVIEW_CLOSE_ID.to_owned()),
                ),
        )
        .child(meta_line(&view.meta))
        .child(field(view, 0, LocalReviewField::Head, on_action))
        .child(field(view, 1, LocalReviewField::Target, on_action))
        .child(button_row(vec![advance_button()], view.busy, on_action))
        .children(view.pending.map(|choice| confirmation(choice, &view.header, on_action)))
        .child(tabs(view, on_action))
        .child(tab_body(view, on_action, on_file_context))
}
