use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{
    AnyElement, Div, Entity, FocusHandle, ScrollHandle, SharedString, Stateful, div, px, rgb,
};
use gpui_base::{h_flex, v_flex};
use gpui_component::input::InputState;
use shared_types::agent_history::AgentArtifact;
use std::rc::Rc;

use crate::atoms::{
    ActionHandler, ScrollRegion, TooltipExt, action_click, caps_title, info_hint, meta_text,
    muted_text, press, pressable, secondary_button, section_title,
};
use crate::copy;
use crate::element_ids::{
    AGENT_LOG_FILES_ID, AGENT_RUN_ARTIFACT_LOAD_MORE_ID, AGENT_RUN_CONSOLE_ID,
    AGENT_RUN_CONSOLE_SELECTOR, AGENT_RUN_EARLIER_ID, AGENT_RUN_FOLLOW_ID,
    AGENT_RUN_HISTORY_LOAD_MORE_ID, AGENT_RUN_LOG_COPY_ID, AGENT_RUN_LOG_WRAP_ID,
    AGENT_RUN_OPEN_FLOW_ID, AGENT_RUN_OPEN_TERMINAL_ID, AGENT_RUN_OPEN_WORKTREE_ID,
    AGENT_RUN_USER_LAYER_ID, AGENT_SETUP_LAYER_HINT_ID, AGENT_WINDOW_BODY_ID,
    AGENT_WINDOW_CLOSE_ID, AGENT_WINDOW_SELECTOR, AGENT_WORKTREE_ROW_PREFIX, agent_run_artifact_id,
    agent_run_console_tab_id, prefixed_id,
};
use crate::messages::escape_control;
use crate::model::{
    AgentRunAction, AgentRunsModel, AgentWindow, CheckLog, ConsoleTab, KIND_HEADERS, OwnedWorktree,
    StatsRow, Worktrees, artifact_name, run_started_label, run_title, usage_view,
};
use crate::molecules::{inspector_field_row, inspector_mono_field_row, selectable_tab};
use crate::organisms::{
    FoldHandler, ModalSections, ModalShell, log_find, log_line_count, log_toggle, log_view,
    modal_bar, modal_empty, modal_footer, modal_shell, modal_title_bar,
};
use crate::theme::{self, ThemeStyle};

type Handler = ActionHandler<AgentRunAction>;

fn window_title(window: AgentWindow) -> &'static str {
    match window {
        AgentWindow::Details => copy::AGENT_PAGE_DETAILS,
        AgentWindow::Log => copy::AGENT_PAGE_LOG_WINDOW,
        AgentWindow::Refused => copy::AGENT_PAGE_REFUSED_WINDOW,
        AgentWindow::Messages => copy::AGENT_PAGE_MESSAGES,
        AgentWindow::Setup => copy::AGENT_PAGE_REPOSITORY_SETUP,
        AgentWindow::Usage => copy::AGENT_PAGE_USAGE_WINDOW,
    }
}

fn window_size(window: AgentWindow) -> (f32, f32) {
    match window {
        AgentWindow::Details | AgentWindow::Log | AgentWindow::Usage => {
            (theme::AGENT_WIDE_WINDOW_WIDTH_PX, theme::AGENT_WIDE_WINDOW_HEIGHT_PX)
        }
        AgentWindow::Refused | AgentWindow::Messages | AgentWindow::Setup => {
            (theme::AGENT_WINDOW_WIDTH_PX, theme::AGENT_WINDOW_HEIGHT_PX)
        }
    }
}

pub fn agent_window(
    window: AgentWindow,
    body: AnyElement,
    focus: &FocusHandle,
    on_action: &Handler,
) -> AnyElement {
    let (width_px, height_px) = window_size(window);
    let close = action_click(on_action, AgentRunAction::CloseWindow);
    let header = modal_title_bar(
        window_title(window),
        None::<Div>,
        AGENT_WINDOW_CLOSE_ID,
        copy::AGENT_PAGE_CLOSE,
        press(close),
    );
    let escape = Rc::clone(on_action);
    modal_shell(
        &ModalShell { selector: AGENT_WINDOW_SELECTOR, width_px, height_px, focus },
        ModalSections {
            header,
            toolbar: div(),
            body: v_flex().flex_1().min_h_0().child(body),
            footer: div(),
        },
        move |_, _, cx| escape(AgentRunAction::CloseWindow, cx),
    )
}

fn scrolled(content: Div) -> AnyElement {
    v_flex()
        .size_full()
        .scroll_y(AGENT_WINDOW_BODY_ID)
        .p(px(theme::SPACE_16_PX))
        .child(content)
        .into_any_element()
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

fn detail_fact(
    model: &AgentRunsModel,
    (label, value): (&'static str, String),
    on_action: &Handler,
) -> Div {
    match label {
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
        _ => inspector_field_row(label, value, None),
    }
}

fn artifact_row(
    artifact: &AgentArtifact,
    selected: bool,
    now_seconds: i64,
    on_action: &Handler,
) -> impl IntoElement + use<> {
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
                        .child(SharedString::from(artifact_name(&artifact.kind))),
                )
                .child(muted_text(meta)),
            ),
        agent_run_artifact_id(&artifact.id),
        press(action_click(on_action, AgentRunAction::OpenArtifact(artifact.id.clone()))),
    )
    .hint(digest)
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

pub fn agent_details_body(
    model: &AgentRunsModel,
    now_seconds: i64,
    tooling: AnyElement,
    on_action: &Handler,
) -> AnyElement {
    let layer = model.user_layer_line().map(|(line, digest)| {
        let line = muted_text(line).id(AGENT_RUN_USER_LAYER_ID).hint(digest);
        layout::inline(layout::COMPACT).child(line).child(info_hint(
            AGENT_SETUP_LAYER_HINT_ID,
            copy::AGENT_PAGE_DETAILS,
            copy::AGENT_RUN_USER_LAYER_ABOUT,
        ))
    });
    let left = layout::column(px(theme::SPACE_16_PX))
        .children(model.detail_facts().into_iter().map(|fact| detail_fact(model, fact, on_action)))
        .children(layer)
        .child(
            layout::column(layout::COMPACT)
                .child(section_title(copy::AGENT_PAGE_FILES))
                .child(artifacts(model, now_seconds, on_action)),
        )
        .children(history_more(model, on_action));
    h_flex()
        .size_full()
        .items_start()
        .child(div().flex_1().min_w_0().h_full().child(scrolled(left)))
        .child(div().flex_1().min_w_0().h_full().child(tooling))
        .into_any_element()
}

pub struct RunLogView<'a> {
    pub log: &'a CheckLog,
    pub find: &'a Entity<InputState>,
    pub scroll: &'a ScrollHandle,
}

fn log_source(model: &AgentRunsModel, tab: ConsoleTab, on_action: &Handler) -> Stateful<Div> {
    selectable_tab(
        agent_run_console_tab_id(tab),
        tab.label(),
        model.console().tab == tab,
        action_click(on_action, AgentRunAction::SetTab(tab)),
    )
}

fn log_sources(model: &AgentRunsModel, on_action: &Handler) -> impl IntoElement + use<> {
    let console = model.console();
    let shown = console.artifact.as_ref().filter(|_| console.tab == ConsoleTab::Artifacts);
    let files = model.log_files().into_iter().map(|file| {
        selectable_tab(
            agent_run_artifact_id(&file.id),
            copy::agent_runs_log_file(&artifact_name(&file.kind), file.size_bytes),
            shown.is_some_and(|cursor| cursor.artifact_id == file.id),
            action_click(on_action, AgentRunAction::OpenArtifact(file.id.clone())),
        )
    });
    layout::column(layout::COMPACT)
        .h_full()
        .p(px(theme::SPACE_8_PX))
        .child(log_source(model, ConsoleTab::Output, on_action))
        .child(log_source(model, ConsoleTab::RawOutput, on_action))
        .children(files)
        .child(log_source(model, ConsoleTab::Egress, on_action))
        .scroll_y(AGENT_LOG_FILES_ID)
}

fn log_tools(model: &AgentRunsModel, view: &RunLogView, on_action: &Handler) -> Div {
    let follow = model.output_pending().then(|| {
        log_toggle(
            AGENT_RUN_FOLLOW_ID,
            copy::AGENT_RUN_FOLLOW,
            model.console().follow,
            action_click(on_action, AgentRunAction::ToggleFollow),
        )
    });
    modal_bar()
        .child(log_find(view.find, view.log))
        .child(div().flex_1())
        .children(follow)
        .child(log_toggle(
            AGENT_RUN_LOG_WRAP_ID,
            copy::REVIEW_CHECK_LOG_WRAP,
            view.log.flow().wrap(),
            action_click(on_action, AgentRunAction::ToggleLogWrap),
        ))
        .child(secondary_button(
            AGENT_RUN_LOG_COPY_ID,
            copy::REVIEW_CHECK_LOG_COPY,
            action_click(on_action, AgentRunAction::CopyLog),
        ))
}

pub fn agent_log_body(
    model: &AgentRunsModel,
    view: &RunLogView,
    on_action: &Handler,
) -> AnyElement {
    let content = model.log_content();
    let more = model.console().artifact.as_ref().is_some_and(|cursor| !cursor.eof);
    let more = (more && model.console().tab == ConsoleTab::Artifacts).then(|| {
        secondary_button(
            AGENT_RUN_ARTIFACT_LOAD_MORE_ID,
            copy::AGENT_RUNS_LOAD_MORE,
            action_click(on_action, AgentRunAction::LoadMoreArtifact),
        )
    });
    let lines = if view.log.line_count() == 0 {
        modal_empty(content.empty, AGENT_RUN_CONSOLE_SELECTOR)
    } else {
        let folds = Rc::clone(on_action);
        let folds: FoldHandler = Rc::new(move |fold, cx| folds(AgentRunAction::FoldLog(fold), cx));
        log_view(AGENT_RUN_CONSOLE_ID, view.log, view.scroll, &folds)
    };
    let footer = modal_footer()
        .child(log_line_count(view.log, content.dropped > 0))
        .children((content.dropped > 0).then(|| copy::agent_runs_dropped_lines(content.dropped)));
    let outline = div()
        .flex_none()
        .w(px(theme::AGENT_LOG_TABS_WIDTH_PX))
        .h_full()
        .border_r_1()
        .border_color(rgb(theme::palette().border))
        .child(log_sources(model, on_action));
    let body = v_flex()
        .flex_1()
        .min_w_0()
        .h_full()
        .child(log_tools(model, view, on_action))
        .children(history_more(model, on_action))
        .children(more)
        .child(lines)
        .child(footer);
    h_flex().size_full().items_start().child(outline).child(body).into_any_element()
}

fn table_row(name: Div, cells: impl IntoIterator<Item = Div>) -> Div {
    h_flex()
        .gap_2()
        .py_1()
        .child(name.flex_none().w(px(theme::AGENT_TABLE_NAME_COLUMN_PX)).truncate())
        .children(
            cells
                .into_iter()
                .map(|cell| cell.flex_none().w(px(theme::AGENT_TABLE_COLUMN_PX)).truncate()),
        )
}

fn text_cell(text: impl Into<SharedString>) -> Div {
    div().type_primary().child(text.into())
}

fn stats_table(headers: [&'static str; 6], rows: &[StatsRow]) -> Div {
    let [name, rest @ ..] = headers;
    let heading = table_row(caps_title(name), rest.map(caps_title));
    let body = rows.iter().map(|row| {
        let [name, rest @ ..] = row;
        table_row(text_cell(name.clone()), rest.iter().map(|cell| text_cell(cell.clone())))
    });
    v_flex().child(heading).children(body)
}

pub fn agent_usage_body(model: &AgentRunsModel) -> AnyElement {
    let Some(usage) = usage_view(model) else {
        return scrolled(div());
    };
    scrolled(
        layout::column(px(theme::SPACE_16_PX))
            .child(meta_text(usage.summary))
            .child(stats_table(KIND_HEADERS, &usage.kinds)),
    )
}

fn wide_row(host: Div, reason: Div, count: Div) -> Div {
    h_flex()
        .items_start()
        .gap_2()
        .py_1()
        .child(host.flex_1().min_w_0())
        .child(reason.flex_1().min_w_0())
        .child(count.flex_none().w(px(theme::AGENT_TABLE_COLUMN_PX)))
}

pub fn agent_refused_body(model: &AgentRunsModel) -> AnyElement {
    let heading = wide_row(
        caps_title(copy::AGENT_PAGE_COLUMN_HOST),
        caps_title(copy::AGENT_PAGE_COLUMN_REASON),
        caps_title(copy::AGENT_PAGE_COLUMN_COUNT),
    );
    let rows = model.refused_addresses().into_iter().map(|(host, reason, count)| {
        wide_row(text_cell(host), text_cell(reason), text_cell(count.to_string()))
    });
    scrolled(v_flex().child(heading).children(rows))
}

fn worktree_row(
    model: &AgentRunsModel,
    index: usize,
    owned: &OwnedWorktree,
    on_action: &Handler,
) -> AnyElement {
    let owner = owned.run_id.and_then(|run_id| model.run(run_id));
    let state = owned.unavailable.then(|| copy::AGENT_WORKTREE_UNAVAILABLE.to_owned());
    let lines = [Some(owned.path.clone()), owner.map(run_title), state];
    let body = div()
        .py_1()
        .child(div().min_w_0().truncate().child(SharedString::from(owned.label.clone())))
        .children(
            lines
                .into_iter()
                .flatten()
                .map(|line| div().min_w_0().truncate().child(muted_text(line))),
        );
    match owner {
        Some(run) => pressable(
            body,
            prefixed_id(AGENT_WORKTREE_ROW_PREFIX, &index.to_string()),
            press(action_click(on_action, AgentRunAction::Select(run.run_id))),
        )
        .into_any_element(),
        None => body.into_any_element(),
    }
}

fn worktree_section(model: &AgentRunsModel, worktrees: &Worktrees, on_action: &Handler) -> Div {
    let rows = match worktrees {
        Worktrees::Pending => Vec::new(),
        Worktrees::Unavailable => {
            vec![muted_text(copy::AGENT_WORKTREE_UNAVAILABLE).into_any_element()]
        }
        Worktrees::Available(rows) if rows.is_empty() => {
            vec![muted_text(copy::AGENT_WORKTREES_EMPTY).into_any_element()]
        }
        Worktrees::Available(rows) => rows
            .iter()
            .enumerate()
            .map(|(index, owned)| worktree_row(model, index, owned, on_action))
            .collect(),
    };
    v_flex().child(section_title(copy::AGENT_WORKTREES_TITLE)).children(rows)
}

pub fn agent_setup_body(
    model: &AgentRunsModel,
    worktrees: &Worktrees,
    panels: [AnyElement; 3],
    on_action: &Handler,
) -> AnyElement {
    let [guide, environment, pool] = panels;
    scrolled(
        layout::column(px(theme::SPACE_16_PX))
            .child(guide)
            .child(environment)
            .child(pool)
            .child(worktree_section(model, worktrees, on_action)),
    )
}
