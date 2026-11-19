use gpui::prelude::*;
use gpui::{AnyElement, Div, ScrollHandle, SharedString, deferred, div, px, rgb, rgba};

use crate::atoms::{
    ActionHandler, ButtonKind, IconName, IconSize, SurfaceVariant, action_click, badge, button,
    icon_sized, muted_text, pressable, section_title, surface,
};
use crate::copy;
use crate::element_ids::{
    AGENT_RUN_ARTIFACT_LOAD_MORE_ID, AGENT_RUN_BANNER_SELECTOR, AGENT_RUN_CONFIRMATION,
    AGENT_RUN_CONSOLE_ID, AGENT_RUN_CONSOLE_SELECTOR, AGENT_RUN_FOLLOW_ID, AGENT_RUN_INSPECTOR_ID,
    AGENT_RUN_INSPECTOR_SELECTOR, AGENT_RUN_MISSING_SELECTOR, AGENT_RUNS_EMPTY_SELECTOR,
    AGENT_RUNS_OPEN_FLOWS_ID, agent_run_artifact_id, agent_run_console_tab_id,
    agent_run_toolbar_id,
};
use crate::model::{
    AgentRunAction, AgentRunsModel, AgentsMode, ArtifactRow, ConsoleTab, RunControl, RunRow,
    Selection,
};
use crate::molecules::{
    LogLine, centred_empty_state, inspector_field_row, inspector_mono_field_row, log_box,
    selectable_tab, timeline_rows,
};
use crate::organisms::{discard_confirmation, modal_frame};
use crate::theme;

type Handler = ActionHandler<AgentRunAction>;

fn idle_state(model: &AgentRunsModel, on_action: &Handler) -> Div {
    if model.unavailable() {
        return centred_empty_state(
            IconName::FolderGit2,
            copy::AGENT_RUNS_NO_REPOSITORY_TITLE,
            copy::AGENT_RUNS_NO_REPOSITORY,
            AGENT_RUNS_EMPTY_SELECTOR,
        );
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
    .child(button(
        ButtonKind::Primary,
        AGENT_RUNS_OPEN_FLOWS_ID,
        copy::AGENT_RUNS_OPEN_FLOWS,
        true,
        action_click(on_action, AgentRunAction::SetMode(AgentsMode::Flows)),
    ))
}

fn toolbar(row: &RunRow, on_action: &Handler) -> Div {
    let palette = theme::palette();
    let id = row.id;
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap_3()
        .px(px(theme::PANEL_PADDING_X_PX))
        .py_2()
        .border_b_1()
        .border_color(rgb(palette.border))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .child(section_title(SharedString::from(row.title.clone()))),
        )
        .child(badge(row.state_label, row.tone))
        .children(row.controls.iter().copied().map(|control| {
            button(
                if control.destructive() { ButtonKind::Danger } else { ButtonKind::Secondary },
                agent_run_toolbar_id(&id, control),
                control.label(),
                true,
                action_click(on_action, AgentRunAction::Control(id, control)),
            )
        }))
}

fn banner(text: String, row: &RunRow) -> Div {
    let color = row.tone.color();
    div()
        .debug_selector(|| AGENT_RUN_BANNER_SELECTOR.to_owned())
        .flex()
        .items_center()
        .gap_2()
        .p_3()
        .rounded_md()
        .border_1()
        .border_color(rgb(color))
        .bg(rgba((color << 8) | theme::AGENT_TONE_WASH_ALPHA))
        .child(icon_sized(IconName::TriangleAlert, IconSize::Status, color))
        .child(div().flex_1().min_w_0().text_sm().child(SharedString::from(text)))
}

fn facts(model: &AgentRunsModel, now_seconds: i64) -> Div {
    div().flex().flex_col().gap_2().child(section_title(copy::AGENT_RUNS_FACTS_TITLE)).children(
        model.facts(now_seconds).into_iter().map(|fact| {
            if fact.label == copy::AGENT_RUN_FACT_WORKTREE {
                inspector_mono_field_row(fact.label, fact.value)
            } else {
                inspector_field_row(fact.label, fact.value, None)
            }
        }),
    )
}

fn timeline(model: &AgentRunsModel, now_seconds: i64) -> Option<Div> {
    let rows = model.timeline(now_seconds);
    (!rows.is_empty()).then(|| {
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(section_title(copy::AGENT_RUNS_STEPS_TITLE))
            .child(timeline_rows(&rows))
    })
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
        ConsoleTab::Output => buffered(&console.output),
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

fn artifact_row(row: &ArtifactRow, on_action: &Handler) -> impl IntoElement {
    let palette = theme::palette();
    let id = agent_run_artifact_id(&row.id);
    pressable(
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .px_2()
            .py_1()
            .rounded_md()
            .text_sm()
            .when(row.selected, |body| body.bg(palette.accent_bg.rgba()))
            .child(div().min_w_0().truncate().child(SharedString::from(row.kind.clone())))
            .child(muted_text(SharedString::from(row.meta.clone()))),
        id,
        true,
        action_click(on_action, AgentRunAction::OpenArtifact(row.id.clone())),
    )
}

fn artifacts(model: &AgentRunsModel, now_seconds: i64, on_action: &Handler) -> Div {
    let rows = model.artifact_rows(now_seconds);
    let more = model.console().artifact.as_ref().is_some_and(|cursor| !cursor.eof);
    div()
        .flex()
        .flex_col()
        .gap_1()
        .children(rows.is_empty().then(|| muted_text(copy::AGENT_RUNS_ARTIFACTS_EMPTY)))
        .children(rows.iter().map(|row| artifact_row(row, on_action)))
        .children(more.then(|| {
            button(
                ButtonKind::Secondary,
                AGENT_RUN_ARTIFACT_LOAD_MORE_ID,
                copy::AGENT_RUNS_LOAD_MORE,
                true,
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
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(div().flex().gap_1().children(tabs))
                .child(selectable_tab(
                    SharedString::from(AGENT_RUN_FOLLOW_ID),
                    copy::AGENT_RUN_FOLLOW,
                    console.follow,
                    action_click(on_action, AgentRunAction::ToggleFollow),
                )),
        )
        .children(
            (console.tab == ConsoleTab::Artifacts)
                .then(|| artifacts(model, now_seconds, on_action)),
        )
        .child(
            log_box(AGENT_RUN_CONSOLE_ID, AGENT_RUN_CONSOLE_SELECTOR, console_lines(model))
                .h(px(theme::AGENT_CONSOLE_HEIGHT_PX))
                .track_scroll(scroll),
        )
}

fn run_body(
    model: &AgentRunsModel,
    row: &RunRow,
    now_seconds: i64,
    scroll: &ScrollHandle,
    on_action: &Handler,
) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(theme::AGENT_INSPECTOR_GAP_PX))
        .children(model.attention().map(|text| banner(text, row)))
        .child(facts(model, now_seconds))
        .children(timeline(model, now_seconds))
        .child(console(model, now_seconds, scroll, on_action))
}

pub fn agent_run_inspector(
    model: &AgentRunsModel,
    now_seconds: i64,
    scroll: &ScrollHandle,
    on_action: &Handler,
) -> Div {
    let pane = surface(SurfaceVariant::Island)
        .debug_selector(|| AGENT_RUN_INSPECTOR_SELECTOR.to_owned())
        .flex_1()
        .min_w_0()
        .h_full();
    let (Selection::Run(_), Some(row)) = (model.selection(), model.selected_row(now_seconds))
    else {
        return pane.child(idle_state(model, on_action).flex_1());
    };
    pane.child(toolbar(&row, on_action)).child(
        div()
            .id(AGENT_RUN_INSPECTOR_ID)
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p(px(theme::PANEL_PADDING_X_PX))
            .child(run_body(model, &row, now_seconds, scroll, on_action)),
    )
}

pub fn agent_run_confirmation(model: &AgentRunsModel, on_action: &Handler) -> Option<AnyElement> {
    let pending = model.pending_confirmation()?;
    let dialog = discard_confirmation(
        AGENT_RUN_CONFIRMATION,
        copy::AGENT_RUNS_CONFIRM_TITLE,
        &pending.subject,
        copy::AGENT_RUNS_CANCEL_WARNING,
        RunControl::Cancel.label(),
        Box::new(action_click(on_action, AgentRunAction::ConfirmControl)),
        Box::new(action_click(on_action, AgentRunAction::DismissConfirm)),
    );
    Some(
        deferred(modal_frame(dialog).bg(theme::MODAL_SCRIM.rgba()))
            .with_priority(1)
            .into_any_element(),
    )
}
