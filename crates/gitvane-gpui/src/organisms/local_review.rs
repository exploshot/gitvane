use crate::molecules::content_layout as layout;
use crate::organisms::modal_around;
use crate::symbols;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, App, ClickEvent, Div, SharedString, Window, div, px};

use super::provider_review::{
    ReviewGutters, action_button as header_action, action_group, grouped_actions, loading_panes,
    pane, review_body, review_frame, review_header, skeleton_column, unavailable_body,
};
use crate::atoms::{
    ActionHandler, BadgeTone, ButtonKind, ClickHandler, IconName, ScrollRegion, SurfaceVariant,
    action_click, action_press_if, badge, button, edit_action, muted_text, press, pressable,
    section_title, surface, text_action, text_input,
};
use crate::copy;
use crate::element_ids::{
    LOCAL_REVIEW_ADVANCE_ID, LOCAL_REVIEW_CANCEL_AGENT_ID, LOCAL_REVIEW_HEAD_ID,
    LOCAL_REVIEW_MERGE_CONFIRMATION, LOCAL_REVIEW_MERGE_ID, LOCAL_REVIEW_REPORT_ID,
    LOCAL_REVIEW_REVISE_ID, LOCAL_REVIEW_RUN_CHECKS_ID, LOCAL_REVIEW_SEND_AGENT_ID,
    LOCAL_REVIEW_SEND_REPLY_ID, LOCAL_REVIEW_SQUASH_ID, LOCAL_REVIEW_TAB_AGENT_ID,
    LOCAL_REVIEW_TAB_CHECKS_ID, LOCAL_REVIEW_TAB_COMMENTS_ID, LOCAL_REVIEW_TARGET_ID,
    REVIEW_SELECT_FILE_SELECTOR, REVIEW_SIDE_SELECTOR, local_review_accept_id,
    local_review_check_row_id, local_review_comment_body_id, local_review_field_id,
    local_review_file_id, local_review_reject_id, local_review_resolve_id, local_review_thread_id,
};
use crate::model::{
    AgentReviewDigest, AgentSuggestionRow, CheckRowView, CheckSeverity, LocalReviewAction,
    LocalReviewField, LocalReviewTab, LocalReviewView, MergeChoice, ReviewAvailability,
    ReviewRunsIntent, ThreadCommentView, ThreadView,
};
use crate::molecules::{
    CentreTabView, RowContext, SelectState, branch_select, centre_tab, empty_state, file_selector,
    labeled_input, open_run_control, tab_track,
};
use crate::organisms::discard_confirmation;
use crate::organisms::{ReportSuggestion, plain_comment_body, review_report};
use crate::theme;
use gpui_base::{h_flex, v_flex};
use gpui_component::scroll::Scrollable;

pub type LocalReviewHandler = ActionHandler<LocalReviewAction>;

fn comment(thread: usize, position: usize, view: &ThreadCommentView) -> Div {
    v_flex()
        .child(muted_text(SharedString::from(view.author.clone())))
        .child(plain_comment_body(local_review_comment_body_id(thread, position), &view.body))
}

pub fn review_thread(
    index: usize,
    view: &ThreadView,
    on_select: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    let resolve_label = if view.resolved { copy::REOPEN } else { copy::COMMON_RESOLVE };
    let id = local_review_thread_id(index);
    let selector_id = id.clone();
    layout::column(layout::COMPACT)
        .py_1()
        .when(view.selected, |row| row.bg(theme::palette().accent_bg.rgba()))
        .child(
            gpui_base::h_flex()
                .justify_between()
                .child(
                    pressable(
                        div().child(SharedString::from(view.location.clone())),
                        id,
                        press(on_select),
                    )
                    .debug_selector(move || selector_id.to_string()),
                )
                .child(
                    layout::inline(layout::NORMAL)
                        .children(view.resolved.then(|| muted_text(copy::COMMON_RESOLVED)))
                        .child({
                            let resolve_id = local_review_resolve_id(index);
                            let selector_id = resolve_id.clone();
                            text_action(resolve_id, resolve_label, press(on_toggle))
                                .debug_selector(move || selector_id.to_string())
                        }),
                ),
        )
        .children(
            view.comments.iter().enumerate().map(|(position, view)| comment(index, position, view)),
        )
}

fn confirmation(choice: MergeChoice, subject: &str, on_action: &LocalReviewHandler) -> AnyElement {
    let (title, warning, label) = match choice {
        MergeChoice::Merge => {
            (copy::LOCAL_REVIEW_MERGE_TITLE, copy::LOCAL_REVIEW_MERGE_WARNING, copy::COMMON_MERGE)
        }
        MergeChoice::Squash => (
            copy::LOCAL_REVIEW_SQUASH_TITLE,
            copy::LOCAL_REVIEW_SQUASH_WARNING,
            copy::COMMON_SQUASH,
        ),
    };
    modal_around(discard_confirmation(
        LOCAL_REVIEW_MERGE_CONFIRMATION,
        title.as_str(),
        subject,
        warning.as_str(),
        label.as_str(),
        Box::new(action_click(on_action, LocalReviewAction::ConfirmMerge)) as ClickHandler,
        Box::new(action_click(on_action, LocalReviewAction::CancelMerge)) as ClickHandler,
    ))
    .show()
}

fn reply_field(view: &LocalReviewView<'_>, on_action: &LocalReviewHandler) -> Div {
    let field = LocalReviewField::Reply;
    let input = text_input(
        local_review_field_id(2),
        view.reply,
        field.placeholder(),
        edit_action(on_action, move |text| LocalReviewAction::Edit(field, text)),
    );
    labeled_input(field.label(), input.on_enter_action(on_action, LocalReviewAction::SendReply))
}

fn branch_field(
    view: &LocalReviewView<'_>,
    (selector, field, chosen): (&'static str, LocalReviewField, &str),
    branches: &[&str],
    on_action: &LocalReviewHandler,
) -> Div {
    branch_select(
        (selector, Some(field.label().into())),
        (Some(chosen), Some(field.placeholder().into())),
        branches,
        SelectState { open: view.menu == Some(field), enabled: !view.busy },
        (
            move |open: bool| LocalReviewAction::Menu(open.then_some(field)),
            move |branch| LocalReviewAction::Edit(field, branch),
        ),
        on_action,
    )
}

fn settle_buttons(
    index: usize,
    row: &AgentSuggestionRow,
    busy: bool,
    on_action: &LocalReviewHandler,
) -> AnyElement {
    button_row(
        vec![
            (
                local_review_accept_id(index),
                copy::LOCAL_REVIEW_ACCEPT.as_str(),
                LocalReviewAction::SettleSuggestion(row.id.clone(), true),
            ),
            (
                local_review_reject_id(index),
                copy::COMMON_REJECT.as_str(),
                LocalReviewAction::SettleSuggestion(row.id.clone(), false),
            ),
        ],
        busy,
        on_action,
    )
    .flex_shrink_0()
    .into_any_element()
}

fn agent_review(
    digest: Option<&AgentReviewDigest>,
    busy: bool,
    on_action: &LocalReviewHandler,
) -> Div {
    let body = match digest {
        None => div().child(muted_text(copy::LOCAL_REVIEW_AGENT_EMPTY)),
        Some(digest) => {
            let suggestions = digest
                .suggestions
                .iter()
                .enumerate()
                .map(|(index, row)| ReportSuggestion {
                    file_path: &row.file_path,
                    line: row.line,
                    body: &row.body,
                    replacement: row.replacement.as_deref(),
                    actions: Some(settle_buttons(index, row, busy, on_action)),
                })
                .collect();
            review_report(
                LOCAL_REVIEW_REPORT_ID,
                &digest.api_audit,
                &digest.dependency_audit,
                suggestions,
            )
        }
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
    layout::inline(layout::NORMAL).children(buttons.into_iter().map(|(id, label, action)| {
        let enabled = !busy || matches!(action, LocalReviewAction::CancelAgentRun);
        let selector = id.clone();
        button(ButtonKind::Secondary, id, label, action_press_if(enabled, on_action, action))
            .debug_selector(move || selector.to_string())
    }))
}

fn send_reply_button() -> ActionButton {
    (
        LOCAL_REVIEW_SEND_REPLY_ID.into(),
        copy::LOCAL_REVIEW_SEND_REPLY.as_str(),
        LocalReviewAction::SendReply,
    )
}

fn send_to_agent_button() -> ActionButton {
    (
        LOCAL_REVIEW_SEND_AGENT_ID.into(),
        copy::LOCAL_REVIEW_SEND_AGENT.as_str(),
        LocalReviewAction::AskSend,
    )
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
    layout::column(layout::COMPACT).children(checks.iter().enumerate().map(|(index, check)| {
        let id = local_review_check_row_id(index);
        h_flex()
            .debug_selector(move || id.to_string())
            .justify_between()
            .gap_2()
            .child(div().min_w_0().child(SharedString::from(check.name.clone())))
            .child(badge(check.status.clone(), severity_tone(check.severity)))
    }))
}

fn checks(view: &LocalReviewView<'_>) -> Div {
    layout::column(layout::COMPACT)
        .child(div().child(muted_text(SharedString::from(view.check_line.clone()))))
        .child(check_rows(&view.checks))
}

fn comments(view: &LocalReviewView<'_>, on_action: &LocalReviewHandler) -> Div {
    let replying = view.threads.iter().any(|thread| thread.selected);
    layout::column(layout::COMPACT)
        .child(section_title(copy::COMMON_THREADS))
        .children(view.threads.is_empty().then(|| muted_text(copy::LOCAL_REVIEW_THREADS_EMPTY)))
        .children(view.threads.iter().enumerate().map(|(index, view)| {
            review_thread(
                index,
                view,
                action_click(on_action, LocalReviewAction::SelectThread(view.id.clone())),
                action_click(on_action, LocalReviewAction::ToggleResolved(view.id.clone())),
            )
        }))
        .children(replying.then(|| reply_field(view, on_action)))
        .child(button_row(
            replying
                .then(send_reply_button)
                .into_iter()
                .chain(view.sendable.then(send_to_agent_button))
                .collect(),
            view.busy,
            on_action,
        ))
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
                        label: tab.label().into(),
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

fn actions(view: Option<&LocalReviewView<'_>>, on_action: &LocalReviewHandler) -> Div {
    let control = |(id, glyph, label): (&'static str, IconName, &'static str), action| {
        let allowed = match view {
            None => (false, copy::REVIEW_LOADING.as_str()),
            Some(view) if view.busy && !matches!(action, LocalReviewAction::CancelAgentRun) => {
                (false, copy::LOCAL_REVIEW_BUSY.as_str())
            }
            Some(_) => (true, label),
        };
        header_action(id, glyph, label, allowed, action_click(on_action, action))
    };
    let agent = || {
        if view.is_some_and(|view| view.agent_running) {
            control(
                (
                    LOCAL_REVIEW_CANCEL_AGENT_ID,
                    IconName::X,
                    copy::LOCAL_REVIEW_CANCEL_AGENT.as_str(),
                ),
                LocalReviewAction::CancelAgentRun,
            )
        } else {
            control(
                (LOCAL_REVIEW_REVISE_ID, IconName::Bot, copy::LOCAL_REVIEW_REVISE.as_str()),
                LocalReviewAction::ReviseWithAgent,
            )
        }
    };
    grouped_actions([
        action_group([control(
            (LOCAL_REVIEW_ADVANCE_ID, IconName::ChevronsRight, copy::LOCAL_REVIEW_ADVANCE.as_str()),
            LocalReviewAction::AdvanceHead,
        )]),
        action_group([
            control(
                (
                    LOCAL_REVIEW_RUN_CHECKS_ID,
                    IconName::CheckCheck,
                    copy::LOCAL_REVIEW_RUN_CHECKS.as_str(),
                ),
                LocalReviewAction::RunChecks,
            ),
            control(
                (LOCAL_REVIEW_MERGE_ID, IconName::GitMerge, copy::COMMON_MERGE.as_str()),
                LocalReviewAction::Ask(MergeChoice::Merge),
            ),
            control(
                (LOCAL_REVIEW_SQUASH_ID, IconName::Layers, copy::COMMON_SQUASH.as_str()),
                LocalReviewAction::Ask(MergeChoice::Squash),
            ),
        ]),
        action_group([agent()]),
    ])
}

fn header(view: Option<&LocalReviewView<'_>>, on_action: &LocalReviewHandler) -> Div {
    let title = match view {
        Some(view) => SharedString::from(view.header.clone()),
        None => SharedString::from(copy::REVIEW_LOADING.as_str()),
    };
    let pills = div()
        .flex()
        .flex_none()
        .items_center()
        .gap_2()
        .children(view.map(|view| badge(view.meta.state, BadgeTone::Neutral)));
    let meta =
        div().flex().items_center().gap_3().h(px(theme::REVIEW_HEADER_META_HEIGHT_PX)).children(
            view.map(|view| {
                muted_text(SharedString::from(format!(
                    "{}{}{}",
                    view.meta.base,
                    symbols::SPACED_ARROW,
                    view.meta.head
                )))
            }),
        );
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
        .gap_1()
        .p_3()
        .child(section_title(copy::COMMON_FILES))
        .children(
            view.files
                .as_ref()
                .is_some_and(Vec::is_empty)
                .then(|| muted_text(copy::LOCAL_REVIEW_FILES_EMPTY)),
        )
        .children(view.files.is_none().then(|| skeleton_column(theme::REVIEW_SKELETON_FILES)))
        .children(view.files.as_ref().filter(|titles| !titles.is_empty()).map(|titles| {
            file_selector(
                titles,
                view.selected_file,
                local_review_file_id,
                LocalReviewAction::SelectFile,
                on_action,
                Some(on_file_context),
            )
        }))
}

fn open_run(view: &LocalReviewView<'_>, on_action: &LocalReviewHandler) -> Option<Div> {
    let handler = Rc::clone(on_action);
    let on_runs: ActionHandler<ReviewRunsIntent> =
        Rc::new(move |intent, cx| handler(LocalReviewAction::Runs(intent), cx));
    open_run_control(view.runs, &on_runs).map(|control| div().flex().justify_end().child(control))
}

fn side(
    view: &LocalReviewView<'_>,
    width: f32,
    branches: &[&str],
    on_action: &LocalReviewHandler,
) -> Scrollable<Div> {
    let head = (LOCAL_REVIEW_HEAD_ID, LocalReviewField::Head, view.head);
    let target = (LOCAL_REVIEW_TARGET_ID, LocalReviewField::Target, view.target);
    pane(width)
        .debug_selector(|| REVIEW_SIDE_SELECTOR.to_owned())
        .gap_3()
        .p_3()
        .scroll_y(REVIEW_SIDE_SELECTOR)
        .children(open_run(view, on_action))
        .children(view.pending.map(|choice| confirmation(choice, &view.header, on_action)))
        .child(branch_field(view, head, branches, on_action))
        .child(branch_field(view, target, branches, on_action))
        .child(tabs(view, on_action))
        .child(tab_body(view, on_action))
}

fn centre(diff: Option<Div>) -> Div {
    let column =
        surface(SurfaceVariant::Island).flex_1().min_w(px(theme::PANE_CENTRE_MIN_PX)).min_h_0();
    match diff {
        Some(diff) => column.child(diff.flex_1().min_h_0()),
        None => column
            .child(empty_state(copy::REVIEW_SELECT_FILE, None, REVIEW_SELECT_FILE_SELECTOR).p_3()),
    }
}

pub struct LocalReviewWorkspace<'a> {
    pub view: Option<&'a LocalReviewView<'a>>,
    pub availability: ReviewAvailability,
    pub tree_width: f32,
    pub side_width: f32,
    pub diff: Option<Div>,
    pub branches: &'a [&'a str],
}

pub fn local_review_workspace(
    props: LocalReviewWorkspace<'_>,
    gutters: ReviewGutters,
    on_action: &LocalReviewHandler,
    on_file_context: &RowContext,
) -> Div {
    let active = props.availability == ReviewAvailability::Loading
        || props.view.is_some_and(|view| view.busy);
    let header = header(props.view, on_action);
    let body = match (props.availability, props.view) {
        (ReviewAvailability::Unavailable, _) => unavailable_body(),
        (_, Some(view)) => review_body()
            .child(tree(view, props.tree_width, on_action, on_file_context))
            .child(gutters.tree)
            .child(centre(props.diff))
            .child(gutters.side)
            .child(side(view, props.side_width, props.branches, on_action)),
        (_, None) => loading_panes(props.tree_width, props.side_width, gutters),
    };
    review_frame(header, active, body)
}
