use std::time::{Duration, SystemTime};

use gitvane_core::ci_runs::ci_blocked_reason;
use gpui::prelude::*;
use gpui::{AnyElement, Div, FocusHandle, ScrollHandle, SharedString, Stateful, div, px, rgb};
use shared_types::ci_runs::{CiAction, CiBlocked, CiJob, CiRun, CiRunState, span_seconds};
use workspace_runtime::ci_workflow::job_columns;

use crate::atoms::{
    ActionHandler, BadgeTone, ButtonKind, ScrollRegion, action_click, badge, button, meta_text,
    muted_text, press, press_if, pressable, scrolled_rows, secondary_button, section_title,
    text_input, virtual_list,
};
use crate::copy;
use crate::element_ids::*;
use crate::model::times::epoch_seconds;
use crate::model::{
    CanvasBounds, CiRunsModel, CiSelection, CiViewAction, PanZoom, ReviewCheckState, short_oid,
};
use crate::molecules::content_layout as layout;
use crate::molecules::{FlowNodeCard, TitleLinks, empty_state, flow_node_card, linked_title};
use crate::organisms::review_side_pane::{check_badge, check_group};
use crate::organisms::{
    CanvasHandler, CanvasLight, LayerFocus, canvas_layers, framed_canvas, visible_cards,
};
use crate::theme::{self, ThemeStyle};

const FILTER_STATES: [CiRunState; 7] = [
    CiRunState::Queued,
    CiRunState::Running,
    CiRunState::Waiting,
    CiRunState::Success,
    CiRunState::Failure,
    CiRunState::Cancelled,
    CiRunState::Skipped,
];

pub struct CiPanel<'a> {
    pub model: &'a CiRunsModel,
    pub canvas: &'a PanZoom,
    pub bounds: &'a CanvasBounds,
    pub focus: &'a FocusHandle,
    pub list_scroll: &'a ScrollHandle,
    pub links: Option<&'a TitleLinks>,
}

pub fn ci_state_tone(state: CiRunState) -> BadgeTone {
    match state {
        CiRunState::Success => BadgeTone::Success,
        CiRunState::Failure => BadgeTone::Danger,
        CiRunState::Running => BadgeTone::Info,
        CiRunState::Queued | CiRunState::Waiting => BadgeTone::Warning,
        CiRunState::Cancelled | CiRunState::Skipped | CiRunState::Unknown => BadgeTone::Neutral,
    }
}

pub(super) fn duration_text(seconds: Option<u64>) -> Option<String> {
    seconds.map(|seconds| copy::elapsed_label(Duration::from_secs(seconds)))
}

fn filter_field(
    id: &'static str,
    value: &str,
    placeholder: &'static str,
    edit: fn(String) -> CiViewAction,
    on_action: &ActionHandler<CiViewAction>,
) -> Div {
    let on_action = on_action.clone();
    div().w(px(theme::CI_FILTER_WIDTH_PX)).child(text_input(
        id,
        value,
        placeholder,
        move |value, _, cx| on_action(edit(value), cx),
    ))
}

fn state_button(
    state: Option<CiRunState>,
    chosen: Option<CiRunState>,
    on_action: &ActionHandler<CiViewAction>,
) -> Stateful<Div> {
    let label = state.map_or(copy::CI_ANY_STATE, copy::ci_state_label);
    let kind = if state == chosen { ButtonKind::Pressed } else { ButtonKind::Ghost };
    button(
        kind,
        SharedString::from(format!("{CI_STATE_PREFIX}-{label}")),
        label,
        press(action_click(on_action, CiViewAction::FilterState(state))),
    )
}

fn toolbar(model: &CiRunsModel, on_action: &ActionHandler<CiViewAction>) -> Div {
    let blocked = model.session.as_ref().and_then(|session| session.support().start);
    let startable = model.session.is_some() && blocked.is_none();
    let states = std::iter::once(None)
        .chain(FILTER_STATES.map(Some))
        .map(|state| state_button(state, model.draft.state, on_action));
    layout::column(layout::NORMAL)
        .child(
            layout::wrap(layout::NORMAL)
                .child(filter_field(
                    CI_BRANCH_ID,
                    &model.draft.branch,
                    copy::CI_BRANCH_FILTER,
                    CiViewAction::EditBranch,
                    on_action,
                ))
                .child(filter_field(
                    CI_WORKFLOW_ID,
                    &model.draft.workflow,
                    copy::CI_WORKFLOW_FILTER,
                    CiViewAction::EditWorkflow,
                    on_action,
                ))
                .child(filter_field(
                    CI_COMMIT_ID,
                    &model.draft.commit,
                    copy::CI_COMMIT_FILTER,
                    CiViewAction::EditCommit,
                    on_action,
                ))
                .child(secondary_button(
                    CI_APPLY_ID,
                    copy::CI_APPLY,
                    action_click(on_action, CiViewAction::ApplyFilter),
                ))
                .child(secondary_button(
                    CI_CLEAR_ID,
                    copy::CI_CLEAR,
                    action_click(on_action, CiViewAction::ClearFilter),
                ))
                .child(button(
                    ButtonKind::Primary,
                    CI_START_ID,
                    copy::CI_START,
                    press_if(startable, action_click(on_action, CiViewAction::OpenStart)),
                )),
        )
        .child(
            layout::wrap(layout::COMPACT)
                .children(states)
                .children(model.stored_notice(epoch_seconds(SystemTime::now())).map(muted_text)),
        )
        .children(blocked.map(|blocked| muted_text(ci_blocked_reason(blocked))))
}

fn run_row(run: &CiRun, picked: bool, on_action: &ActionHandler<CiViewAction>) -> AnyElement {
    let palette = theme::palette();
    let facts = [
        run.ref_name.clone(),
        Some(short_oid(&run.head_oid)),
        run.actor.clone(),
        duration_text(run.duration_seconds()),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join("  ");
    let row = div()
        .h(px(theme::sized(theme::CI_ROW_HEIGHT_PX)))
        .px_2()
        .flex()
        .items_center()
        .gap_2()
        .overflow_hidden()
        .when(picked, |row| row.bg(rgb(palette.surface_raised)))
        .child(
            div()
                .w(px(theme::CI_STATE_COLUMN_WIDTH_PX))
                .flex_none()
                .flex()
                .child(badge(copy::ci_state_label(run.state), ci_state_tone(run.state))),
        )
        .child(
            layout::column(px(0.0))
                .min_w_0()
                .child(div().truncate().child(run.name.clone()))
                .child(muted_text(facts).truncate()),
        );
    pressable(
        row,
        SharedString::from(format!("{CI_RUN_PREFIX}-{}", run.id)),
        press(action_click(on_action, CiViewAction::Select(run.id.clone()))),
    )
    .into_any_element()
}

fn run_list(props: &CiPanel<'_>, on_action: &ActionHandler<CiViewAction>) -> Div {
    let model = props.model;
    let total = model.runs.len();
    let column = layout::column(layout::COMPACT)
        .w(px(theme::CI_LIST_WIDTH_PX))
        .flex_none()
        .min_h_0()
        .h_full();
    if total == 0 {
        let (line, detail) = model.empty_lines();
        return column.child(empty_state(line, detail, CI_EMPTY_SELECTOR));
    }
    let window = scrolled_rows(props.list_scroll, total, theme::sized(theme::CI_ROW_HEIGHT_PX));
    let picked = model.selected.as_ref().map(|selected| selected.id.as_str());
    let rows = window
        .clone()
        .filter_map(|position| model.runs.get(position))
        .map(|run| run_row(run, picked == Some(run.id.as_str()), on_action))
        .collect();
    column
        .child(
            virtual_list(
                CI_LIST_ID,
                props.list_scroll,
                total,
                window,
                theme::sized(theme::CI_ROW_HEIGHT_PX),
                rows,
            )
            .flex_1()
            .min_h_0(),
        )
        .children(model.next_page.map(|_| {
            secondary_button(
                CI_MORE_ID,
                copy::CI_LOAD_MORE,
                action_click(on_action, CiViewAction::LoadMore),
            )
        }))
}

fn run_actions(model: &CiRunsModel, run: &CiRun, on_action: &ActionHandler<CiViewAction>) -> Div {
    let support = model.session.as_ref().map(|session| session.support());
    let finished = run.state.finished();
    let running = (!finished).then_some(copy::CI_REASON_RUNNING);
    let failed = matches!(run.state, CiRunState::Failure | CiRunState::Cancelled);
    let entries = [
        (CI_RERUN_ALL_ID, copy::CI_RERUN_ALL, CiAction::RerunAll, running),
        (
            CI_RERUN_FAILED_ID,
            copy::CI_RERUN_FAILED,
            CiAction::RerunFailed,
            running.or((!failed).then_some(copy::CI_REASON_NOTHING_FAILED)),
        ),
        (
            CI_CANCEL_RUN_ID,
            copy::CI_CANCEL_RUN,
            CiAction::Cancel,
            finished.then_some(copy::CI_REASON_FINISHED),
        ),
    ];
    let mut reasons: Vec<SharedString> = Vec::new();
    let mut buttons = Vec::new();
    for (id, label, action, state_reason) in entries {
        let blocked = support.and_then(|support| support.blocked(action)).map(|blocked| {
            let reason = ci_blocked_reason(blocked);
            match blocked {
                CiBlocked::Provider | CiBlocked::ServerVersion => {
                    SharedString::from(copy::ci_action_blocked(label, reason))
                }
                _ => SharedString::from(reason),
            }
        });
        let sending = model.sending.then_some(copy::CI_REASON_SENDING);
        let reason = blocked.or(sending.or(state_reason).map(SharedString::from));
        let enabled = reason.is_none();
        if let Some(reason) = reason
            && !reasons.contains(&reason)
        {
            reasons.push(reason);
        }
        buttons.push(button(
            ButtonKind::Secondary,
            id,
            label,
            press_if(enabled, action_click(on_action, CiViewAction::Ask(action))),
        ));
    }
    let commit = secondary_button(
        CI_SHOW_COMMIT_ID,
        copy::CI_SHOW_COMMIT,
        action_click(on_action, CiViewAction::ShowCommit(run.head_oid.clone())),
    );
    let browser = run.web_url.clone().map(|url| {
        secondary_button(
            CI_OPEN_RUN_ID,
            copy::CI_OPEN_IN_BROWSER,
            action_click(on_action, CiViewAction::OpenUrl(url)),
        )
    });
    layout::column(layout::COMPACT)
        .child(
            layout::wrap(layout::NORMAL).children(buttons).child(commit).children(browser).child(
                secondary_button(
                    CI_CLOSE_RUN_ID,
                    copy::CI_CLOSE_RUN,
                    action_click(on_action, CiViewAction::CloseRun),
                ),
            ),
        )
        .children(reasons.into_iter().map(muted_text))
}

fn job_card(job: &CiJob, slot: usize, picked: bool, rect: crate::model::Rect, scale: f32) -> Div {
    let tone = ci_state_tone(job.state);
    flow_node_card(&FlowNodeCard {
        selector: SharedString::from(format!("{CI_JOB_PREFIX}-{slot}")),
        kind: copy::CI_JOB_KIND,
        label: &job.name,
        meta: [job.stage.clone(), duration_text(span_seconds(job.started_at, job.finished_at))]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join("  "),
        accent: tone.color(),
        bar: job.state.active(),
        rect,
        selected: picked,
        state: Some((tone, copy::ci_state_label(job.state))),
        scale,
        label_lines: theme::FLOW_NODE_LABEL_LINES,
        compact: false,
    })
}

fn job_detail(
    model: &CiRunsModel,
    selected: &CiSelection,
    job: &CiJob,
    on_action: &ActionHandler<CiViewAction>,
) -> Div {
    let blocked = model.session.as_ref().and_then(|session| session.support().logs);
    let steps = selected.steps_of(job).iter().map(|step| {
        layout::row(layout::NORMAL)
            .child(badge(copy::ci_state_label(step.state), ci_state_tone(step.state)))
            .child(div().truncate().child(step.name.clone()))
            .children(
                duration_text(span_seconds(step.started_at, step.finished_at)).map(muted_text),
            )
    });
    let content = layout::column(layout::COMPACT)
        .child(
            layout::row(layout::NORMAL)
                .child(section_title(job.name.clone()))
                .child(button(
                    ButtonKind::Secondary,
                    CI_OPEN_LOG_ID,
                    copy::CI_OPEN_LOG,
                    press_if(
                        blocked.is_none() && job.has_log,
                        action_click(on_action, CiViewAction::OpenLog(job.id.clone())),
                    ),
                ))
                .children(job.web_url.clone().map(|url| {
                    secondary_button(
                        SharedString::from(format!("{CI_OPEN_RUN_ID}-job")),
                        copy::CI_OPEN_IN_BROWSER,
                        action_click(on_action, CiViewAction::OpenUrl(url)),
                    )
                })),
        )
        .children(blocked.map(|blocked| muted_text(ci_blocked_reason(blocked))))
        .children((!job.has_log).then(|| muted_text(copy::CI_REASON_NO_LOG)))
        .children(steps)
        .h_full()
        .scroll_y(CI_JOB_DETAIL_ID);
    div().h(px(theme::CI_JOB_DETAIL_HEIGHT_PX)).flex_none().child(content)
}

fn job_graph(
    props: &CiPanel<'_>,
    selected: &CiSelection,
    jobs: &[CiJob],
    on_canvas: &CanvasHandler,
) -> Div {
    let viewport = props.canvas.viewport();
    let cards = visible_cards(&selected.scene, viewport, |slot, rect| {
        let job = jobs.get(slot)?;
        let picked = selected.job.as_deref() == Some(job.id.as_str());
        Some(job_card(job, slot, picked, rect, viewport.scale))
    });
    framed_canvas(
        props.focus,
        props.bounds,
        canvas_layers(
            (viewport, viewport.zoom_percent()),
            &selected.scene,
            None,
            cards,
            props.bounds,
            on_canvas,
            LayerFocus {
                fit_width: false,
                reset_zoom: false,
                lanes: false,
                light: CanvasLight::Even,
            },
        ),
        on_canvas,
    )
    .flex_1()
    .min_h_0()
    .debug_selector(|| CI_GRAPH_SELECTOR.to_owned())
}

pub fn ci_check_state(state: CiRunState) -> ReviewCheckState {
    match state {
        CiRunState::Success => ReviewCheckState::Passed,
        CiRunState::Failure | CiRunState::Unknown => ReviewCheckState::Failed,
        CiRunState::Cancelled => ReviewCheckState::Cancelled,
        CiRunState::Skipped => ReviewCheckState::Skipped,
        CiRunState::Queued | CiRunState::Running | CiRunState::Waiting => ReviewCheckState::Running,
    }
}

fn stage_groups(jobs: &[CiJob], on_action: &ActionHandler<CiViewAction>) -> Div {
    let groups = job_columns(jobs).into_iter().map(|members| {
        let listed: Vec<&CiJob> = members.iter().filter_map(|slot| jobs.get(*slot)).collect();
        let title = listed.first().and_then(|job| job.stage.clone());
        let rows = listed.iter().map(|job| {
            let row = layout::inline(layout::NORMAL)
                .child(check_badge(ci_check_state(job.state)))
                .child(layout::flexible().truncate().child(job.name.clone()))
                .children(
                    duration_text(span_seconds(job.started_at, job.finished_at)).map(meta_text),
                );
            pressable(
                row,
                SharedString::from(format!("{CI_JOB_PREFIX}-{}", job.id)),
                press(action_click(on_action, CiViewAction::PickJob(job.id.clone()))),
            )
        });
        let title = title.map_or(copy::CI_JOBS.into(), SharedString::from);
        check_group(title, listed.len(), rows)
    });
    let content = layout::column(layout::LOOSE).children(groups).h_full().scroll_y(CI_JOBS_ID);
    div().flex_1().min_h_0().debug_selector(|| CI_GRAPH_SELECTOR.to_owned()).child(content)
}

fn run_detail(
    props: &CiPanel<'_>,
    on_action: &ActionHandler<CiViewAction>,
    on_canvas: &CanvasHandler,
) -> Div {
    let column = layout::flexible().flex().flex_col().gap_2().min_h_0().h_full();
    let Some(selected) = &props.model.selected else {
        return column.child(empty_state(copy::CI_PICK_RUN, None, CI_EMPTY_SELECTOR));
    };
    if selected.gone {
        return column.child(empty_state(copy::CI_RUN_GONE, None, CI_EMPTY_SELECTOR));
    }
    let Some(detail) = selected.detail() else {
        return column.child(empty_state(copy::CI_LOADING, None, CI_EMPTY_SELECTOR));
    };
    let run = &detail.run;
    let header =
        layout::wrap(layout::NORMAL)
            .child(badge(copy::ci_state_label(run.state), ci_state_tone(run.state)))
            .child(section_title(run.name.clone()))
            .children(run.title.clone().map(|title| {
                div()
                    .type_primary()
                    .text_color(rgb(theme::palette().text_muted))
                    .child(linked_title((TITLE_ISSUES_ID, 0_usize), title, &[], props.links))
            }))
            .child(muted_text(short_oid(&run.head_oid)));
    let column = column.child(header).child(run_actions(props.model, run, on_action));
    if detail.jobs.is_empty() {
        let empty = if detail.jobs_offered {
            copy::CI_NO_JOBS
        } else {
            ci_blocked_reason(CiBlocked::ServerVersion)
        };
        return column.child(empty_state(empty, None, CI_EMPTY_SELECTOR));
    }
    let graphed = detail.jobs.iter().any(|job| !job.needs.is_empty());
    let jobs = if graphed {
        job_graph(props, selected, &detail.jobs, on_canvas)
    } else {
        stage_groups(&detail.jobs, on_action)
    };
    column.child(jobs).children(
        selected.picked_job().map(|job| job_detail(props.model, selected, job, on_action)),
    )
}

pub fn ci_panel(
    props: &CiPanel<'_>,
    on_action: &ActionHandler<CiViewAction>,
    on_canvas: &CanvasHandler,
) -> Div {
    layout::column(layout::NORMAL)
        .debug_selector(|| CI_RUNS_PANEL_SELECTOR.to_owned())
        .size_full()
        .min_h_0()
        .p(px(theme::SPACE_16_PX))
        .child(toolbar(props.model, on_action))
        .child(
            layout::row(layout::LOOSE)
                .items_stretch()
                .flex_1()
                .min_h_0()
                .child(run_list(props, on_action))
                .child(run_detail(props, on_action, on_canvas)),
        )
}
