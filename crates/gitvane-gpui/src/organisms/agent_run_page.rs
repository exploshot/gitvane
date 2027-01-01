use crate::molecules::content_layout as layout;
use crate::organisms::modal_around;
use crate::symbols;
use gpui::prelude::*;
use gpui::{AnyElement, Div, SharedString, div, px, rgb};
use gpui_base::{h_flex, v_flex};
use shared_types::agent_runtime::RunFailure;
use shared_types::agent_tooling::WaitingToolCall;
use shared_types::{AgentRun, RunState};
use texts::Caption;
use workspace_runtime::{ReadableKind, ReadableLine};

use crate::atoms::{
    ActionHandler, BadgeTone, ButtonKind, IconName, ScrollRegion, StatusKind, SurfaceVariant,
    action_click, badge, button, caps_title, meta_text, mono_text, muted_text, offline_markdown,
    press, section_title, status_icon, surface, text_action,
};
use crate::copy;
use crate::element_ids::{
    AGENT_PAGE_DETAILS_ID, AGENT_PAGE_FACTS_ID, AGENT_PAGE_LOG_ID, AGENT_PAGE_MESSAGES_ID,
    AGENT_PAGE_REASON_LOG_ID, AGENT_PAGE_REFUSED_ID, AGENT_RUN_APPROVE_ENVIRONMENT_ID,
    AGENT_RUN_CHANGE_AGENT_ACCESS_ID, AGENT_RUN_CONFIRMATION, AGENT_RUN_INSPECTOR_ID,
    AGENT_RUN_MISSING_SELECTOR, AGENT_RUN_TICKET_ID, AGENT_RUNS_EMPTY_SELECTOR,
    agent_run_answer_id, agent_run_later_answer_id, agent_run_toolbar_id, agent_tool_call_allow_id,
    agent_tool_call_deny_id,
};
use crate::messages::escape_control;
use crate::model::times::MILLIS_PER_SECOND;
use crate::model::{
    ActivityKind, ActivityRow, AgentRunAction, AgentRunsModel, AgentWindow, RunAccount, RunControl,
    pool_account, refused_commit, run_kind_label, run_state_label, run_state_tone, run_title,
    tool_call_deadline,
};
use crate::molecules::{
    agent_no_repository, centred_empty_state, inspector_field_row, outlined_card, timeline_row,
};
use crate::organisms::{answer_body, discard_confirmation};
use crate::theme::{self, ThemeStyle};

type Handler = ActionHandler<AgentRunAction>;

pub struct RunPage<'a> {
    pub model: &'a AgentRunsModel,
    pub now_seconds: i64,
    pub activity: &'a [ActivityRow],
    pub changed_files: Option<AnyElement>,
    pub accounts: &'a [RunAccount],
}

fn idle_state(model: &AgentRunsModel) -> Div {
    if let Some(reason) = model.unavailable_reason() {
        return agent_no_repository(reason);
    }
    if !model.loaded() {
        return div();
    }
    if !model.scope_is_empty() {
        return centred_empty_state(
            IconName::Info,
            copy::AGENT_RUNS_SELECTION_MISSING,
            copy::AGENT_RUNS_SELECT_RUN,
            AGENT_RUN_MISSING_SELECTOR,
        );
    }
    centred_empty_state(
        IconName::Bot,
        copy::AGENT_RUNS_EMPTY_TITLE,
        copy::AGENT_RUNS_EMPTY,
        AGENT_RUNS_EMPTY_SELECTOR,
    )
}

fn window_button<L: Into<Caption>>(
    id: &'static str,
    label: L,
    window: AgentWindow,
    on_action: &Handler,
) -> impl IntoElement + use<L> {
    let label: Caption = label.into();
    button(
        ButtonKind::Ghost,
        id,
        label,
        press(action_click(on_action, AgentRunAction::OpenWindow(window))),
    )
}

fn agent_access_action(
    run: &AgentRun,
    model: &AgentRunsModel,
    on_action: &Handler,
) -> Option<AnyElement> {
    let show = !model.folder_missing(run)
        && (run.failure == Some(RunFailure::IsolationUnavailable)
            || (run.state == RunState::Queued && model.repository_choice_unset(run)));
    show.then(|| {
        button(
            ButtonKind::Secondary,
            AGENT_RUN_CHANGE_AGENT_ACCESS_ID,
            copy::AGENT_ACCESS_CHANGE_SETTING,
            press(action_click(on_action, AgentRunAction::OpenAgentAccessQuestion)),
        )
        .into_any_element()
    })
}

fn environment_approval_action(run: &AgentRun, on_action: &Handler) -> Option<AnyElement> {
    refused_commit(run).map(|_| {
        button(
            ButtonKind::Secondary,
            AGENT_RUN_APPROVE_ENVIRONMENT_ID,
            copy::AGENT_ENV_APPROVE_TITLE,
            press(action_click(on_action, AgentRunAction::ApproveEnvironment)),
        )
        .into_any_element()
    })
}

fn reason(run: &AgentRun, model: &AgentRunsModel) -> Option<String> {
    if matches!(run.state, RunState::Failed | RunState::RecoveryBlocked) {
        return None;
    }
    let waiting = model.calls_of(run.run_id).next();
    waiting
        .map(|call| copy::agent_run_waits_for(call.tool.wire_name()))
        .or_else(|| model.failure_reason())
}

fn summary(run: &AgentRun, page: &RunPage) -> String {
    let RunPage { model, now_seconds, accounts, .. } = *page;
    let account = model.selected_model_pool().and_then(|pool| pool_account(pool, accounts));
    [
        model.repository_label(run),
        Some(run_kind_label(run.kind).to_owned()),
        account.or_else(|| run.provider.as_deref().map(escape_control)),
        model.duration_label(now_seconds),
        model.tokens_total(run.run_id).map(copy::agent_runs_tokens),
        model
            .change_set()
            .filter(|set| set.total_files > 0)
            .map(|set| copy::agent_changes_totals(set.total_files, set.added, set.removed)),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(symbols::DOT_SEPARATOR)
}

fn head(run: &AgentRun, page: &RunPage, on_action: &Handler) -> Div {
    let id = run.run_id;
    let model = page.model;
    let controls = model.controls_of(run).into_iter().map(|control| {
        button(
            match control {
                RunControl::Publish => ButtonKind::Primary,
                control if control.destructive() => ButtonKind::Danger,
                _ => ButtonKind::Secondary,
            },
            agent_run_toolbar_id(&id, control),
            control.label(),
            press(action_click(on_action, AgentRunAction::Control(id, control))),
        )
    });
    let actions = layout::inline(layout::NORMAL)
        .flex_none()
        .child(window_button(
            AGENT_PAGE_MESSAGES_ID,
            copy::COMMON_MESSAGES,
            AgentWindow::Messages,
            on_action,
        ))
        .child(window_button(
            AGENT_PAGE_DETAILS_ID,
            copy::COMMON_DETAILS,
            AgentWindow::Details,
            on_action,
        ))
        .children(agent_access_action(run, model, on_action))
        .children(environment_approval_action(run, on_action))
        .children(controls);
    let state = div()
        .flex_none()
        .type_secondary()
        .text_color(rgb(run_state_tone(run.state).color()))
        .child(run_state_label(run.state));
    let facts = [reason(run, model), Some(summary(run, page))]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(symbols::DOT_SEPARATOR);
    layout::column(layout::COMPACT)
        .flex_none()
        .px(px(theme::SPACE_16_PX))
        .py(px(theme::SPACE_8_PX))
        .border_b_1()
        .border_color(rgb(theme::palette().border))
        .child(
            layout::inline(layout::NORMAL)
                .child(div().flex_1().min_w_0().truncate().child(section_title(run_title(run))))
                .child(actions),
        )
        .child(
            layout::inline(layout::NORMAL)
                .child(state)
                .children(
                    model
                        .folder_missing(run)
                        .then(|| badge(copy::AGENT_RUN_FOLDER_MISSING, BadgeTone::Danger)),
                )
                .child(meta_text(facts).min_w_0().truncate()),
        )
}

fn card(tone: BadgeTone) -> Div {
    outlined_card()
        .gap(layout::NORMAL)
        .flex_none()
        .border_color(rgb(tone.color()))
        .p(px(theme::SPACE_12_PX))
}

fn answer_card(call: &WaitingToolCall, now_seconds: i64, on_action: &Handler) -> Div {
    let palette = theme::palette();
    let answer = |approve| {
        let call_id = call.call_id.clone();
        press(action_click(on_action, AgentRunAction::AnswerToolCall { call_id, approve }))
    };
    let lines = call.arguments.lines().map(|line| mono_text(escape_control(line), palette.text));
    card(BadgeTone::Warning)
        .child(section_title(copy::agent_tool_call_title(call.tool.wire_name())))
        .child(div().radius_md().p_2().bg(rgb(palette.surface)).children(lines))
        .children(
            (call.hidden_characters > 0)
                .then(|| muted_text(copy::agent_tool_call_hidden(call.hidden_characters))),
        )
        .child(muted_text(tool_call_deadline(call, now_seconds)))
        .child(
            layout::row(layout::COMPACT)
                .child(button(
                    ButtonKind::Primary,
                    agent_tool_call_allow_id(&call.call_id),
                    copy::AGENT_TOOL_CALL_ALLOW.as_str(),
                    answer(true),
                ))
                .child(button(
                    ButtonKind::Secondary,
                    agent_tool_call_deny_id(&call.call_id),
                    copy::AGENT_TOOL_CALL_DENY.as_str(),
                    answer(false),
                )),
        )
}

fn result_card(run: &AgentRun, model: &AgentRunsModel, on_action: &Handler) -> Option<Div> {
    match run.state {
        RunState::Failed | RunState::RecoveryBlocked => {
            model.refusal_reason().or_else(|| model.failure_reason()).map(|reason| {
                card(BadgeTone::Danger)
                    .child(section_title(copy::COMMON_FAILED.as_str()))
                    .child(div().type_primary().child(SharedString::from(reason)))
                    .child(layout::row(layout::COMPACT).child(window_button(
                        AGENT_PAGE_REASON_LOG_ID,
                        copy::COMMON_OPEN_LOG,
                        AgentWindow::Log,
                        on_action,
                    )))
            })
        }
        RunState::Completed | RunState::Idle if model.answer_pending() => Some(
            card(BadgeTone::Neutral)
                .child(section_title(copy::COMMON_RESULT))
                .child(muted_text(copy::JOB_LOADING_AGENT_RUN_OUTPUT)),
        ),
        RunState::Completed | RunState::Idle => model.answer().map(|answer| {
            let later = model.later_answer().map(|later| {
                let body = answer_body(&agent_run_later_answer_id(&run.run_id), later);
                v_flex().child(section_title(copy::AGENT_PAGE_LATER_REPLY)).child(body)
            });
            card(BadgeTone::Success)
                .child(section_title(copy::COMMON_RESULT))
                .child(answer_body(&agent_run_answer_id(&run.run_id), answer))
                .children(later)
        }),
        _ => None,
    }
}

fn latest_output_card(model: &AgentRunsModel) -> Option<Div> {
    let run_id = model.live_output_run()?;
    let row = px(theme::sized(theme::AGENT_PAGE_EXCERPT_ROW_PX));
    let lines = model.output_tail();
    let empty = lines.is_empty().then(|| muted_text(copy::AGENT_OUTPUT_NONE_YET));
    let said = |line: &ReadableLine| line.kind == ReadableKind::Text;
    let blocks = lines.chunk_by(|first, next| said(first) && said(next)).enumerate();
    let text = blocks.map(|(index, block)| match block {
        [tool] if !said(tool) => div()
            .flex_none()
            .h(row)
            .truncate()
            .child(mono_text(tool.text.clone(), theme::palette().text)),
        words => {
            let id = (agent_run_answer_id(&run_id), index);
            let source = words.iter().map(|line| line.text.as_str()).collect::<Vec<_>>();
            div().flex_none().type_primary().child(offline_markdown(id, source.join("\n")))
        }
    });
    Some(
        card(BadgeTone::Neutral).child(section_title(copy::AGENT_OUTPUT_LATEST)).child(
            v_flex()
                .h(row * theme::AGENT_PAGE_EXCERPT_LINES as f32)
                .overflow_hidden()
                .when(!lines.is_empty(), |tail| tail.justify_end())
                .children(empty)
                .children(text),
        ),
    )
}

fn activity_icon(kind: ActivityKind, failed: bool) -> (StatusKind, BadgeTone) {
    match kind {
        ActivityKind::Prepared | ActivityKind::Message | ActivityKind::Commit => {
            (StatusKind::Success, BadgeTone::Neutral)
        }
        ActivityKind::ToolCall { refused: false }
        | ActivityKind::File
        | ActivityKind::Command { succeeded: Some(true) } => {
            (StatusKind::Success, BadgeTone::Neutral)
        }
        ActivityKind::Command { succeeded: Some(false) } => {
            (StatusKind::Failure, BadgeTone::Danger)
        }
        ActivityKind::Command { succeeded: None } => (StatusKind::Pending, BadgeTone::Neutral),
        ActivityKind::Refused if !failed => (StatusKind::Attention, BadgeTone::Neutral),
        ActivityKind::ToolCall { refused: true } | ActivityKind::Refused => {
            (StatusKind::Attention, BadgeTone::Warning)
        }
        ActivityKind::Finished => (StatusKind::Success, BadgeTone::Success),
        ActivityKind::Stopped => (StatusKind::Pending, BadgeTone::Neutral),
        ActivityKind::StepFailed | ActivityKind::Failed => {
            (StatusKind::Attention, BadgeTone::Danger)
        }
    }
}

fn activity_row(index: usize, row: &ActivityRow, run: &AgentRun, on_action: &Handler) -> Div {
    let failed = matches!(run.state, RunState::Failed | RunState::RecoveryBlocked);
    let (icon, tone) = activity_icon(row.kind, failed);
    let offset = row.at_ms.map(|at_ms| {
        let millis = at_ms.saturating_sub(run.created_at_ms).max(0);
        copy::agent_activity_offset(millis / MILLIS_PER_SECOND)
    });
    let link = (row.kind == ActivityKind::Refused).then(|| {
        window_button(
            AGENT_PAGE_REFUSED_ID,
            copy::AGENT_PAGE_SHOW_LIST,
            AgentWindow::Refused,
            on_action,
        )
    });
    let text = div()
        .type_primary()
        .line_clamp(theme::AGENT_PAGE_EXCERPT_LINES)
        .child(SharedString::from(row.text.clone()));
    timeline_row(Some(offset.into_iter().collect()), status_icon(icon, tone.color()), text)
        .when(index > 0, |body| body.border_t_1().border_color(rgb(theme::palette().border)))
        .when(row.kind == ActivityKind::Refused, |body| {
            body.radius_md().border_1().border_color(rgb(tone.color()))
        })
        .children(link)
}

fn happened(run: &AgentRun, page: &RunPage, on_action: &Handler) -> Div {
    let heading = h_flex().justify_between().child(caps_title(copy::COMMON_WHAT_HAPPENED)).child(
        window_button(AGENT_PAGE_LOG_ID, copy::AGENT_PAGE_FULL_LOG, AgentWindow::Log, on_action),
    );
    let rows = page.activity.iter().enumerate();
    let waits = matches!(run.state, RunState::Queued | RunState::WaitingForAccount);
    let waiting = waits.then(|| page.model.state_tail()).flatten();
    layout::column(layout::COMPACT)
        .child(heading)
        .children(waiting.map(|(line, _)| muted_text(line)))
        .child(v_flex().children(rows.map(|(index, row)| activity_row(index, row, run, on_action))))
}

fn facts(model: &AgentRunsModel, now_seconds: i64, on_action: &Handler) -> Div {
    let ticket = model.selected_run().and_then(|run| run.ticket_ref.as_deref());
    layout::column(layout::NORMAL)
        .child(caps_title(copy::AGENT_RUNS_FACTS_TITLE))
        .children(
            model
                .facts(now_seconds)
                .into_iter()
                .map(|(label, value)| inspector_field_row(label, value, None)),
        )
        .children(ticket.map(|ticket| {
            let open = action_click(on_action, AgentRunAction::OpenTicket(ticket.to_owned()));
            let link = text_action(AGENT_RUN_TICKET_ID, escape_control(ticket), press(open));
            inspector_field_row(copy::AGENT_RUN_FACT_TICKET, "", Some(link))
        }))
}

pub fn agent_run_page(page: RunPage, on_action: &Handler) -> Div {
    let pane = surface(SurfaceVariant::Island).flex_1().min_w_0().h_full();
    let model = page.model;
    let Some(run) = model.selected_run() else {
        return pane.child(idle_state(model).flex_1());
    };
    let calls =
        model.calls_of(run.run_id).map(|call| answer_card(call, page.now_seconds, on_action));
    let stream = layout::column(px(theme::SPACE_16_PX))
        .max_w(px(theme::AGENT_PAGE_STREAM_MAX_WIDTH_PX))
        .children(calls)
        .children(latest_output_card(model))
        .children(result_card(run, model, on_action))
        .child(happened(run, &page, on_action));
    let header = head(run, &page, on_action);
    let side = layout::column(px(theme::SPACE_16_PX))
        .child(facts(model, page.now_seconds, on_action))
        .children(page.changed_files);
    pane.child(header).child(
        h_flex()
            .flex_1()
            .min_h_0()
            .items_start()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .scroll_y(AGENT_RUN_INSPECTOR_ID)
                    .p(px(theme::SPACE_16_PX))
                    .child(stream),
            )
            .child(
                div()
                    .flex_none()
                    .w(px(theme::AGENT_PAGE_FACTS_WIDTH_PX))
                    .h_full()
                    .scroll_y(AGENT_PAGE_FACTS_ID)
                    .p(px(theme::SPACE_16_PX))
                    .child(side),
            ),
    )
}

pub fn agent_run_confirmation(model: &AgentRunsModel, on_action: &Handler) -> Option<AnyElement> {
    let (subject, control) = model.pending_confirmation()?;
    let (title, warning, confirm) = match control {
        RunControl::Publish => (
            copy::AGENT_RUNS_REPLACE_TITLE.as_str(),
            copy::AGENT_RUNS_REPLACE_WARNING.as_str(),
            copy::AGENT_RUNS_REPLACE_CONFIRM.as_str(),
        ),
        _ => (
            copy::AGENT_RUNS_CONFIRM_TITLE.as_str(),
            copy::AGENT_RUNS_CANCEL_WARNING.as_str(),
            RunControl::Cancel.label(),
        ),
    };
    Some(
        modal_around(discard_confirmation(
            AGENT_RUN_CONFIRMATION,
            title,
            &subject,
            warning,
            confirm,
            Box::new(action_click(on_action, AgentRunAction::ConfirmControl)),
            Box::new(action_click(on_action, AgentRunAction::DismissConfirm)),
        ))
        .show(),
    )
}
