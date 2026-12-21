use gpui::prelude::*;
use gpui::{AnyElement, Div, ElementId, ScrollHandle, SharedString, div, px, rgb};
use shared_types::AgentRun;
use shared_types::agent_history::AgentArtifact;

use crate::atoms::{
    ActionHandler, ButtonKind, IconName, ScrollRegion, SurfaceVariant, action_click, badge, button,
    muted_text, press, pressable, progress_bar, scrollbar_frame, secondary_button, section_title,
    surface,
};
use crate::copy;
use crate::element_ids::{
    AGENT_RUN_ARTIFACT_LOAD_MORE_ID, AGENT_RUN_CONFIRMATION, AGENT_RUN_CONSOLE_ID,
    AGENT_RUN_CONSOLE_SELECTOR, AGENT_RUN_FOLLOW_ID, AGENT_RUN_INSPECTOR_ID,
    AGENT_RUN_INSPECTOR_SELECTOR, AGENT_RUN_MISSING_SELECTOR, AGENT_RUN_OPEN_FLOW_ID,
    AGENT_RUNS_EMPTY_SELECTOR, SCROLL_FRAME_SUFFIX, agent_run_artifact_id,
    agent_run_console_tab_id, agent_run_detail_tab_id, agent_run_toolbar_id,
};
use crate::messages::escape_control;
use crate::model::{
    AgentRunAction, AgentRunsModel, ConsoleTab, DETAIL_TAB_CONSOLE, DETAIL_TAB_OVERVIEW,
    RunControl, run_controls, run_started_label, run_state_label, run_state_tone, run_title,
};
use crate::molecules::{
    LogLine, agent_no_repository, centred_empty_state, inspector_field_row,
    inspector_mono_field_row, labelled_row, log_box, selectable_tab, timeline_rows,
};
use crate::organisms::{discard_confirmation, scrim_modal};
use crate::theme::{self, ThemeStyle};
use gpui_base::{h_flex, v_flex};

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

fn toolbar(run: &AgentRun, on_action: &Handler) -> Div {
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
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .child(section_title(SharedString::from(run_title(run)))),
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
}

fn facts(model: &AgentRunsModel, now_seconds: i64, on_action: &Handler) -> Div {
    v_flex().gap_2().child(section_title(copy::AGENT_RUNS_FACTS_TITLE)).children(
        model.facts(now_seconds).into_iter().map(|(label, value)| match label {
            copy::AGENT_RUN_FACT_WORKTREE => inspector_mono_field_row(label, value),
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
                h_flex()
                    .gap_2()
                    .child(div().min_w_0().truncate().child(SharedString::from(value)))
                    .children(
                        model
                            .selected_progress()
                            .and_then(|progress| progress.percent())
                            .map(progress_bar),
                    ),
            ),
            _ => inspector_field_row(label, value, None),
        }),
    )
}

fn console_lines(model: &AgentRunsModel) -> Vec<LogLine> {
    let palette = theme::palette();
    let console = model.console();
    let plain =
        |text: &str, color: u32| LogLine { text: SharedString::from(text.to_owned()), color };
    let buffered = |buffer: &crate::model::LineBuffer| {
        let dropped = (buffer.dropped() > 0)
            .then(|| plain(&copy::agent_runs_dropped_lines(buffer.dropped()), palette.text_muted));
        dropped
            .into_iter()
            .chain(buffer.lines().iter().map(|line| plain(line, palette.text)))
            .collect::<Vec<_>>()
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
                vec![plain(copy::AGENT_RUNS_EGRESS_EMPTY, palette.text_muted)]
            } else {
                lines.iter().map(|line| plain(line, palette.text)).collect()
            }
        }
    }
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
    pressable(
        h_flex()
            .justify_between()
            .gap_2()
            .px_2()
            .py_1()
            .radius_md()
            .type_primary()
            .when(selected, |body| body.bg(palette.accent_bg.rgba()))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .child(SharedString::from(escape_control(&artifact.kind))),
            )
            .child(muted_text(meta)),
        agent_run_artifact_id(&artifact.id),
        press(action_click(on_action, AgentRunAction::OpenArtifact(artifact.id.clone()))),
    )
}

fn artifacts(model: &AgentRunsModel, now_seconds: i64, on_action: &Handler) -> Div {
    let rows = model.artifacts();
    let cursor = model.console().artifact.as_ref();
    let more = cursor.is_some_and(|cursor| !cursor.eof);
    let open = cursor.map(|cursor| cursor.artifact_id.as_str());
    v_flex()
        .gap_1()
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
    scroll: &ScrollHandle,
    on_action: &Handler,
) -> Div {
    let console = model.console();
    let tabs = ConsoleTab::EVERY.into_iter().map(|tab| {
        selectable_tab(
            agent_run_console_tab_id(tab),
            tab.label(),
            console.tab == tab,
            action_click(on_action, AgentRunAction::SetTab(tab)),
        )
    });
    v_flex()
        .gap_2()
        .child(h_flex().justify_between().child(div().flex().gap_1().children(tabs)).child(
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
        .child(
            scrollbar_frame(
                (ElementId::from(AGENT_RUN_CONSOLE_ID), SCROLL_FRAME_SUFFIX),
                scroll,
                log_box(AGENT_RUN_CONSOLE_ID, AGENT_RUN_CONSOLE_SELECTOR, console_lines(model)),
            )
            .h(px(theme::AGENT_CONSOLE_HEIGHT_PX))
            .flex_none(),
        )
}

pub fn agent_run_inspector(
    model: &AgentRunsModel,
    now_seconds: i64,
    scroll: &ScrollHandle,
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
    let tabs = div()
        .flex()
        .gap_1()
        .child(tab(DETAIL_TAB_OVERVIEW, copy::AGENT_RUN_DETAIL_OVERVIEW))
        .child(tab(DETAIL_TAB_CONSOLE, copy::AGENT_RUN_DETAIL_CONSOLE))
        .children(panels.iter().map(|&(id, label, _)| tab(id, label)));
    let body = if selected == DETAIL_TAB_CONSOLE {
        console(model, now_seconds, scroll, on_action).into_any_element()
    } else if let Some((.., body)) = panels.into_iter().find(|(id, ..)| *id == selected) {
        body
    } else {
        let rows = model.timeline(now_seconds);
        v_flex()
            .gap(px(theme::SPACE_16_PX))
            .child(facts(model, now_seconds, on_action))
            .when(!rows.is_empty(), |body| {
                body.child(
                    v_flex()
                        .gap_2()
                        .child(section_title(copy::AGENT_RUNS_STEPS_TITLE))
                        .child(timeline_rows(&rows)),
                )
            })
            .into_any_element()
    };
    pane.child(toolbar(run, on_action)).child(
        div()
            .flex_1()
            .min_h_0()
            .scroll_y(AGENT_RUN_INSPECTOR_ID)
            .p(px(theme::SPACE_16_PX))
            .child(v_flex().gap(px(theme::SPACE_16_PX)).child(tabs).child(body)),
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
