use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{AnyElement, Div, Entity, ListState, SharedString, div, px, rgb};
use gpui_component::input::InputState;
use shared_types::agent_history::AgentArtifact;
use shared_types::agent_runtime::RunFailure;
use shared_types::agent_tooling::WaitingToolCall;
use shared_types::{AgentRun, RunState};

use crate::atoms::{
    ActionHandler, ButtonKind, IconName, ScrollRegion, SurfaceVariant, action_click, badge, button,
    input_field, mono_text, muted_text, press, pressable, progress_bar, resize_list,
    secondary_button, section_title, surface,
};
use crate::copy;
use crate::element_ids::{
    AGENT_MAP_CONSOLE_ID, AGENT_MAP_OPEN_RUN_ID, AGENT_RUN_ARTIFACT_LOAD_MORE_ID,
    AGENT_RUN_CHANGE_AGENT_ACCESS_ID, AGENT_RUN_CONFIRMATION, AGENT_RUN_CONSOLE_ID,
    AGENT_RUN_CONSOLE_SELECTOR, AGENT_RUN_EARLIER_ID, AGENT_RUN_FOLLOW_ID,
    AGENT_RUN_HISTORY_LOAD_MORE_ID, AGENT_RUN_INSPECTOR_ID, AGENT_RUN_INSPECTOR_SELECTOR,
    AGENT_RUN_MISSING_SELECTOR, AGENT_RUN_OPEN_FLOW_ID, AGENT_RUN_OPEN_TERMINAL_ID,
    AGENT_RUN_OPEN_WORKTREE_ID, AGENT_RUNS_EMPTY_SELECTOR, agent_run_artifact_id,
    agent_run_console_tab_id, agent_run_detail_tab_id, agent_run_toolbar_id,
    agent_tool_call_allow_id, agent_tool_call_deny_id,
};
use crate::messages::escape_control;
use crate::model::{
    AgentRunAction, AgentRunsModel, AgentsMode, ConsoleTab, DETAIL_TAB_CONSOLE,
    DETAIL_TAB_OVERVIEW, RunControl, line_matches, run_controls, run_started_label,
    run_state_label, run_state_tone, run_title, tool_call_deadline,
};
use crate::molecules::{
    LogLine, agent_no_repository, centred_empty_state, inspector_field_row,
    inspector_mono_field_row, labelled_row, log_list, selectable_tab, timeline_rows,
};
use crate::organisms::{discard_confirmation, scrim_modal};
use crate::theme::{self, ThemeStyle};
use gpui_base::h_flex;

type Handler = ActionHandler<AgentRunAction>;

pub type DetailPanel = (&'static str, &'static str, AnyElement);

fn idle_state(model: &AgentRunsModel) -> Div {
    if let Some(reason) = model.unavailable_reason() {
        return agent_no_repository(reason);
    }
    if !model.loaded() {
        return div();
    }
    if !model.runs().is_empty() {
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

fn agent_access_action(
    run: &AgentRun,
    model: &AgentRunsModel,
    on_action: &Handler,
) -> Option<AnyElement> {
    let show = run.failure == Some(RunFailure::IsolationUnavailable)
        || (run.state == RunState::Queued && model.repository_choice_unset(run.state));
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

fn toolbar(run: &AgentRun, model: &AgentRunsModel, on_action: &Handler) -> Div {
    let palette = theme::palette();
    let id = run.run_id;
    h_flex()
        .flex_none()
        .gap_3()
        .px(px(theme::SPACE_16_PX))
        .py_2()
        .border_b_1()
        .border_color(rgb(palette.border))
        .child(
            layout::flexible().truncate().child(section_title(SharedString::from(run_title(run)))),
        )
        .child(badge(run_state_label(run.state), run_state_tone(run.state)))
        .children(run_controls(run.state, run.kind).into_iter().map(|control| {
            button(
                if control.destructive() { ButtonKind::Danger } else { ButtonKind::Secondary },
                agent_run_toolbar_id(&id, control),
                control.label(),
                press(action_click(on_action, AgentRunAction::Control(id, control))),
            )
        }))
        .children(agent_access_action(run, model, on_action))
}

fn waiting_call(call: &WaitingToolCall, now_seconds: i64, on_action: &Handler) -> Div {
    let palette = theme::palette();
    let answer = |approve| {
        let call_id = call.call_id.clone();
        press(action_click(on_action, AgentRunAction::AnswerToolCall { call_id, approve }))
    };
    let lines = call.arguments.lines().map(|line| mono_text(escape_control(line), palette.text));
    layout::column(layout::NORMAL)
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
                    ButtonKind::Secondary,
                    agent_tool_call_allow_id(&call.call_id),
                    copy::AGENT_TOOL_CALL_ALLOW,
                    answer(true),
                ))
                .child(button(
                    ButtonKind::Secondary,
                    agent_tool_call_deny_id(&call.call_id),
                    copy::AGENT_TOOL_CALL_DENY,
                    answer(false),
                )),
        )
}

fn facts(model: &AgentRunsModel, now_seconds: i64, on_action: &Handler) -> Div {
    let rows = model.facts(now_seconds).into_iter().map(|(label, value)| match label {
        copy::AGENT_RUN_FACT_ID => inspector_mono_field_row(label, value),
        copy::AGENT_RUN_FACT_WORKTREE => {
            let open = model.openable_worktree().map(|_| {
                secondary_button(
                    AGENT_RUN_OPEN_WORKTREE_ID,
                    copy::AGENT_RUNS_OPEN_WORKTREE,
                    action_click(on_action, AgentRunAction::OpenWorktree),
                )
            });
            let offered = model.terminal_place().is_some() || model.machine_terminal().is_some();
            let terminal = offered.then(|| {
                secondary_button(
                    AGENT_RUN_OPEN_TERMINAL_ID,
                    copy::AGENT_RUNS_OPEN_TERMINAL,
                    action_click(on_action, AgentRunAction::OpenTerminal),
                )
            });
            inspector_field_row(label, value, open).children(terminal)
        }
        copy::AGENT_RUN_FACT_EARLIER => {
            let open = model.earlier_run().map(|earlier| {
                secondary_button(
                    AGENT_RUN_EARLIER_ID,
                    copy::AGENT_RUNS_OPEN_RUN,
                    action_click(on_action, AgentRunAction::Select(earlier)),
                )
            });
            inspector_field_row(label, value, open)
        }
        copy::AGENT_RUN_FACT_FLOW => {
            let open = model.flow_link().map(|_| {
                secondary_button(
                    AGENT_RUN_OPEN_FLOW_ID,
                    copy::AGENT_RUNS_OPEN_FLOW,
                    action_click(on_action, AgentRunAction::OpenFlowRun),
                )
            });
            inspector_field_row(label, value, open)
        }
        copy::AGENT_RUN_FACT_PROGRESS => labelled_row(
            label,
            layout::inline(layout::NORMAL)
                .child(div().min_w_0().truncate().child(SharedString::from(value)))
                .children(
                    model
                        .selected_progress()
                        .and_then(|progress| progress.percent())
                        .map(progress_bar),
                ),
        ),
        _ => inspector_field_row(label, value, None),
    });
    let layer = model
        .user_layer_line()
        .into_iter()
        .flat_map(|line| [muted_text(line), muted_text(copy::AGENT_RUN_USER_LAYER_DISCLAIMER)]);
    layout::column(layout::NORMAL)
        .child(section_title(copy::AGENT_RUNS_FACTS_TITLE))
        .children(rows)
        .children(layer)
}

fn history_more(model: &AgentRunsModel, on_action: &Handler) -> Option<Div> {
    let notices = model.history_notices();
    (!notices.is_empty()).then(|| {
        layout::column(layout::COMPACT).children(notices.into_iter().map(muted_text)).child(
            secondary_button(
                AGENT_RUN_HISTORY_LOAD_MORE_ID,
                copy::AGENT_RUNS_LOAD_MORE,
                action_click(on_action, AgentRunAction::LoadMoreHistory),
            ),
        )
    })
}

fn console_lines(model: &AgentRunsModel) -> Vec<LogLine> {
    let palette = theme::palette();
    let console = model.console();
    let plain =
        |text: &str, color: u32| LogLine { text: SharedString::from(text.to_owned()), color };
    let shared = |text: &SharedString| LogLine { text: text.clone(), color: palette.text };
    let buffered = |buffer: &crate::model::LineBuffer| {
        let dropped = (buffer.dropped() > 0)
            .then(|| plain(&copy::agent_runs_dropped_lines(buffer.dropped()), palette.text_muted));
        let unmatched = (!buffer.lines().is_empty() && buffer.visible().is_empty())
            .then(|| plain(copy::AGENT_RUNS_LOG_NO_MATCHES, palette.text_muted));
        let visible = buffer.visible().iter().map(shared);
        dropped.into_iter().chain(visible).chain(unmatched).collect::<Vec<_>>()
    };
    match console.tab {
        ConsoleTab::Output if model.output_pending() => {
            vec![plain(copy::AGENT_RUNS_OUTPUT_PENDING, palette.text_muted)]
        }
        ConsoleTab::Output => buffered(&console.output)
            .into_iter()
            .chain(model.state_tail().map(|(text, tone)| plain(&text, tone.color())))
            .collect(),
        ConsoleTab::Artifacts if console.artifact.is_some() => buffered(&console.artifact_text),
        ConsoleTab::Artifacts => vec![plain(copy::AGENT_RUNS_ARTIFACT_PICK, palette.text_muted)],
        ConsoleTab::Egress => {
            let lines = model.egress_lines();
            if lines.is_empty() {
                return vec![plain(copy::AGENT_RUNS_EGRESS_EMPTY, palette.text_muted)];
            }
            let matched: Vec<LogLine> = lines
                .iter()
                .filter(|line| line_matches(line, &console.needle))
                .map(|line| plain(line, palette.text))
                .collect();
            if matched.is_empty() {
                vec![plain(copy::AGENT_RUNS_LOG_NO_MATCHES, palette.text_muted)]
            } else {
                matched
            }
        }
    }
}

pub fn sync_console(model: &AgentRunsModel, list: &ListState) {
    resize_list(list, console_lines(model).len(), theme::sized(theme::LOG_ROW_PX));
}

fn artifact_row(
    artifact: &AgentArtifact,
    selected: bool,
    now_seconds: i64,
    on_action: &Handler,
) -> impl IntoElement {
    let palette = theme::palette();
    let created = run_started_label(artifact.created_at_ms, now_seconds);
    let meta = copy::agent_runs_artifact_meta(artifact.size_bytes, &created);
    let digest = copy::agent_runs_artifact_digest(&escape_control(&artifact.sha256_hex));
    let head = h_flex().justify_between().gap_2();
    pressable(
        div()
            .px_2()
            .py_1()
            .radius_md()
            .type_primary()
            .when(selected, |body| body.bg(palette.accent_bg.rgba()))
            .child(
                head.child(
                    div()
                        .min_w_0()
                        .truncate()
                        .child(SharedString::from(escape_control(&artifact.kind))),
                )
                .child(muted_text(meta)),
            )
            .child(div().min_w_0().truncate().child(muted_text(digest))),
        agent_run_artifact_id(&artifact.id),
        press(action_click(on_action, AgentRunAction::OpenArtifact(artifact.id.clone()))),
    )
}

fn artifacts(model: &AgentRunsModel, now_seconds: i64, on_action: &Handler) -> Div {
    let rows = model.artifacts();
    let cursor = model.console().artifact.as_ref();
    let more = cursor.is_some_and(|cursor| !cursor.eof);
    let open = cursor.map(|cursor| cursor.artifact_id.as_str());
    layout::column(layout::COMPACT)
        .children(rows.is_empty().then(|| muted_text(copy::AGENT_RUNS_ARTIFACTS_EMPTY)))
        .children(rows.iter().map(|artifact| {
            let selected = open == Some(artifact.id.as_str());
            artifact_row(artifact, selected, now_seconds, on_action)
        }))
        .children(more.then(|| {
            secondary_button(
                AGENT_RUN_ARTIFACT_LOAD_MORE_ID,
                copy::AGENT_RUNS_LOAD_MORE,
                action_click(on_action, AgentRunAction::LoadMoreArtifact),
            )
        }))
}

fn console(
    model: &AgentRunsModel,
    now_seconds: i64,
    list: &ListState,
    filter: &Entity<InputState>,
    on_action: &Handler,
) -> Div {
    let console = model.console();
    let lines = console_lines(model);
    resize_list(list, lines.len(), theme::sized(theme::LOG_ROW_PX));
    let tabs = ConsoleTab::EVERY.into_iter().map(|tab| {
        selectable_tab(
            agent_run_console_tab_id(tab),
            tab.label(),
            console.tab == tab,
            action_click(on_action, AgentRunAction::SetTab(tab)),
        )
    });
    layout::column(layout::NORMAL)
        .child(h_flex().justify_between().child(layout::row(layout::COMPACT).children(tabs)).child(
            selectable_tab(
                SharedString::from(AGENT_RUN_FOLLOW_ID),
                copy::AGENT_RUN_FOLLOW,
                console.follow,
                action_click(on_action, AgentRunAction::ToggleFollow),
            ),
        ))
        .children(
            (console.tab == ConsoleTab::Artifacts)
                .then(|| artifacts(model, now_seconds, on_action)),
        )
        .children(history_more(model, on_action))
        .child(input_field(filter))
        .child(
            log_list(AGENT_RUN_CONSOLE_ID, AGENT_RUN_CONSOLE_SELECTOR, list, lines)
                .h(px(theme::AGENT_CONSOLE_HEIGHT_PX))
                .flex_none(),
        )
}

pub fn agent_run_inspector(
    model: &AgentRunsModel,
    now_seconds: i64,
    list: &ListState,
    filter: &Entity<InputState>,
    on_action: &Handler,
    panels: Vec<DetailPanel>,
) -> Div {
    let pane = surface(SurfaceVariant::Island)
        .debug_selector(|| AGENT_RUN_INSPECTOR_SELECTOR.to_owned())
        .flex_1()
        .min_w_0()
        .h_full();
    let Some(run) = model.selected_run() else {
        return pane.child(idle_state(model).flex_1());
    };
    let requested = model.detail_tab();
    let selected =
        if requested == DETAIL_TAB_CONSOLE || panels.iter().any(|(id, ..)| *id == requested) {
            requested
        } else {
            DETAIL_TAB_OVERVIEW
        };
    let tab = |id: &'static str, label: &'static str| {
        selectable_tab(
            agent_run_detail_tab_id(id),
            label,
            selected == id,
            action_click(on_action, AgentRunAction::SetDetailTab(id)),
        )
    };
    let tabs = layout::row(layout::COMPACT)
        .child(tab(DETAIL_TAB_OVERVIEW, copy::AGENT_RUN_DETAIL_OVERVIEW))
        .child(tab(DETAIL_TAB_CONSOLE, copy::AGENT_RUN_DETAIL_CONSOLE))
        .children(panels.iter().map(|&(id, label, _)| tab(id, label)));
    let body = if selected == DETAIL_TAB_CONSOLE {
        console(model, now_seconds, list, filter, on_action).into_any_element()
    } else if let Some((.., body)) = panels.into_iter().find(|(id, ..)| *id == selected) {
        body
    } else {
        let rows = model.timeline(now_seconds);
        layout::column(px(theme::SPACE_16_PX))
            .child(facts(model, now_seconds, on_action))
            .when(model.history_loaded(), |body| {
                let steps = layout::column(layout::NORMAL)
                    .child(section_title(copy::AGENT_RUNS_STEPS_TITLE));
                body.child(if rows.is_empty() {
                    steps.child(muted_text(copy::AGENT_RUNS_STEPS_EMPTY))
                } else {
                    steps.child(timeline_rows(&rows))
                })
            })
            .children(history_more(model, on_action))
            .into_any_element()
    };
    let calls = model.calls_of(run.run_id).map(|call| waiting_call(call, now_seconds, on_action));
    pane.child(toolbar(run, model, on_action)).child(
        div()
            .flex_1()
            .min_h_0()
            .scroll_y(AGENT_RUN_INSPECTOR_ID)
            .p(px(theme::SPACE_16_PX))
            .child(layout::column(px(theme::SPACE_16_PX)).children(calls).child(tabs).child(body)),
    )
}

pub fn agent_map_console(
    model: &AgentRunsModel,
    now_seconds: i64,
    list: &ListState,
    filter: &Entity<InputState>,
    on_action: &Handler,
) -> Option<Div> {
    let run = model.selected_run()?;
    let header = h_flex()
        .justify_between()
        .gap_2()
        .child(
            layout::flexible().truncate().child(section_title(SharedString::from(run_title(run)))),
        )
        .child(secondary_button(
            AGENT_MAP_OPEN_RUN_ID,
            copy::AGENT_MAP_OPEN_RUN,
            action_click(on_action, AgentRunAction::SetMode(AgentsMode::Runs)),
        ));
    let body = layout::column(layout::NORMAL).child(header).child(console(
        model,
        now_seconds,
        list,
        filter,
        on_action,
    ));
    Some(
        div().flex_none().p(px(theme::SPACE_16_PX)).child(
            div()
                .max_h(px(theme::AGENT_MAP_CONSOLE_MAX_HEIGHT_PX))
                .scroll_y(AGENT_MAP_CONSOLE_ID)
                .child(body),
        ),
    )
}

pub fn agent_run_confirmation(model: &AgentRunsModel, on_action: &Handler) -> Option<AnyElement> {
    let subject = model.pending_confirmation()?;
    Some(scrim_modal(discard_confirmation(
        AGENT_RUN_CONFIRMATION,
        copy::AGENT_RUNS_CONFIRM_TITLE,
        &subject,
        copy::AGENT_RUNS_CANCEL_WARNING,
        RunControl::Cancel.label(),
        Box::new(action_click(on_action, AgentRunAction::ConfirmControl)),
        Box::new(action_click(on_action, AgentRunAction::DismissConfirm)),
    )))
}
