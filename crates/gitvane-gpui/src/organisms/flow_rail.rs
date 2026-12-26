use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    AnyElement, Div, ElementId, Entity, MouseButton, ScrollHandle, SharedString, div, px, rgb,
};
use gpui_component::input::InputState;

use crate::atoms::{
    ActionHandler, IconName, StatusKind, SurfaceVariant, action_click, flow_leading_px, flow_rows,
    flow_window_after, input_field, press_if, scrollbar_frame, status_dot, status_icon, surface,
    text_action,
};
use crate::copy;
use crate::element_ids::{
    FLOW_EMPTY_SELECTOR, FLOW_IMPORT_ID, FLOW_LIST_ID, FLOW_RAIL_SECTION_PREFIX,
    FLOW_RAIL_SELECTOR, FLOW_RUNS_EMPTY_SELECTOR, FLOW_SEARCH_ID, SCROLL_FRAME_SUFFIX,
    flow_rail_run_id, flow_row_selector,
};
use crate::model::{
    ExecutionRow, FlowAction, FlowField, FlowLibraryModel, FlowSection, RowHeights,
    flow_version_label,
};
use crate::molecules::{RailRowView, SectionAction, empty_state, flow_rail_row, section_header};
use crate::theme;
use gpui_base::v_flex;
use shared_types::flow::FlowExecution;

const RUN_LIST_CHILD: usize = 2;

fn run_icon(row: &ExecutionRow) -> impl IntoElement + use<> {
    status_icon(StatusKind::of_tone(row.tone), row.tone.color())
}

fn library_rows(
    model: &FlowLibraryModel,
    on_action: &ActionHandler<FlowAction>,
) -> Vec<AnyElement> {
    let palette = theme::palette();
    model
        .visible()
        .into_iter()
        .map(|summary| {
            let dot =
                status_dot(if summary.archived { palette.text_muted } else { palette.success });
            flow_rail_row(
                RailRowView {
                    selector: flow_row_selector(&summary.id).into(),
                    label: SharedString::from(summary.name.clone()),
                    meta: Some(flow_version_label(summary.latest_version).into()),
                    detail: None,
                    selected: model.selected_id() == Some(summary.id.as_str()),
                },
                dot,
                action_click(on_action, FlowAction::Open(summary.id.clone())),
            )
            .into_any_element()
        })
        .collect()
}

fn run_row(row: ExecutionRow, on_action: &ActionHandler<FlowAction>) -> AnyElement {
    flow_rail_row(
        RailRowView {
            selector: flow_rail_run_id(&row.id),
            label: SharedString::from(
                [row.title.as_str(), row.branch.as_str()].join(copy::DOT_SEPARATOR),
            ),
            meta: Some(SharedString::from(row.started.clone())),
            detail: None,
            selected: row.selected,
        },
        run_icon(&row),
        action_click(on_action, FlowAction::ShowRun(row.id.clone())),
    )
    .into_any_element()
}

fn run_list(
    model: &FlowLibraryModel,
    order: &[&FlowExecution],
    now_seconds: i64,
    scroll: &ScrollHandle,
    on_action: &ActionHandler<FlowAction>,
) -> Div {
    let heights = RowHeights::uniform(order.len(), theme::sized(theme::ROW_H_PX));
    let leading = flow_leading_px(scroll, RUN_LIST_CHILD);
    let window = flow_window_after(scroll, &heights, leading);
    let rows = order[window.clone()]
        .iter()
        .map(|execution| run_row(model.runs().row_of(execution, now_seconds), on_action))
        .collect();
    flow_rows(&heights, window, rows).flex_none()
}

fn section(
    kind: FlowSection,
    title: &'static str,
    count: usize,
    action: Option<SectionAction>,
    model: &FlowLibraryModel,
    on_action: &ActionHandler<FlowAction>,
) -> Div {
    v_flex().flex_none().child(section_header(
        FLOW_RAIL_SECTION_PREFIX,
        kind as usize,
        title,
        Some(count.to_string().into()),
        model.panes().section_open(kind),
        action_click(on_action, FlowAction::ToggleSection(kind)),
        action,
    ))
}

pub fn flow_rail(
    model: &FlowLibraryModel,
    now_seconds: i64,
    search: &Entity<InputState>,
    scroll: &ScrollHandle,
    on_action: &ActionHandler<FlowAction>,
) -> Div {
    let search_action = Rc::clone(on_action);
    let palette = theme::palette();
    let flows = library_rows(model, on_action);
    let runs = model.runs().rail_order();
    let open = |kind: FlowSection| model.panes().section_open(kind);
    let flows_empty = model.loaded().then(|| {
        empty_state(copy::FLOWS_EMPTY_LIBRARY, None, FLOW_EMPTY_SELECTOR).px_3().into_any_element()
    });
    let runs_empty = model.runs().loaded().then(|| {
        empty_state(copy::FLOWS_RAIL_RUNS_EMPTY, None, FLOW_RUNS_EMPTY_SELECTOR)
            .px_3()
            .into_any_element()
    });
    let new_action = SectionAction {
        icon: IconName::Plus,
        label: copy::FLOWS_NEW,
        on_click: Box::new(action_click(on_action, FlowAction::OpenNew)),
    };
    let flow_count = flows.len();
    let run_count = runs.len();
    let flow_body = if flows.is_empty() { flows_empty.into_iter().collect() } else { flows };
    let run_body = open(FlowSection::Runs).then(|| {
        if runs.is_empty() {
            div().children(runs_empty)
        } else {
            run_list(model, &runs, now_seconds, scroll, on_action)
        }
    });
    surface(SurfaceVariant::Island)
        .debug_selector(|| FLOW_RAIL_SELECTOR.to_owned())
        .flex_none()
        .h_full()
        .w(px(model.panes().rail().rendered_width()))
        .child(
            v_flex()
                .flex_none()
                .gap_1()
                .p(px(theme::SPACE_8_PX))
                .child(
                    input_field(search)
                        .id(FLOW_SEARCH_ID)
                        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                            search_action(FlowAction::Focus(FlowField::Search), cx)
                        }),
                )
                .child(text_action(
                    FLOW_IMPORT_ID,
                    copy::FLOWS_IMPORT,
                    press_if(!model.pending(), action_click(on_action, FlowAction::OpenImport)),
                )),
        )
        .child(scrollbar_frame(
            (ElementId::from(FLOW_LIST_ID), SCROLL_FRAME_SUFFIX),
            scroll,
            v_flex()
                .id(FLOW_LIST_ID)
                .border_t_1()
                .border_color(rgb(palette.border))
                .child(
                    v_flex()
                        .flex_none()
                        .child(section(
                            FlowSection::Flows,
                            copy::FLOWS_RAIL_TITLE,
                            flow_count,
                            Some(new_action),
                            model,
                            on_action,
                        ))
                        .children(
                            open(FlowSection::Flows).then_some(flow_body).into_iter().flatten(),
                        ),
                )
                .child(section(
                    FlowSection::Runs,
                    copy::FLOWS_RAIL_RUNS_TITLE,
                    run_count,
                    None,
                    model,
                    on_action,
                ))
                .children(run_body),
        ))
}
