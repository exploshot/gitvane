use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, Div, Entity, MouseButton, SharedString, div, px, rgb};
use gpui_component::input::InputState;

use crate::atoms::{
    ActionHandler, BadgeTone, IconName, IconSize, SurfaceVariant, action_click, icon_sized,
    input_field, status_dot, surface, text_action,
};
use crate::copy;
use crate::element_ids::{
    FLOW_EMPTY_SELECTOR, FLOW_IMPORT_ID, FLOW_LIST_ID, FLOW_RAIL_SECTION_PREFIX,
    FLOW_RAIL_SELECTOR, FLOW_RUNS_EMPTY_SELECTOR, FLOW_SEARCH_ID, flow_rail_run_id,
    flow_row_selector,
};
use crate::model::{
    ExecutionRow, FlowAction, FlowField, FlowLibraryModel, FlowSection, flow_version_label,
};
use crate::molecules::{RailRowView, SectionAction, empty_state, flow_rail_row, section_header};
use crate::theme;

fn run_icon(row: &ExecutionRow) -> impl IntoElement + use<> {
    let name = match row.tone {
        BadgeTone::Success => IconName::CircleCheck,
        BadgeTone::Danger => IconName::CircleX,
        BadgeTone::Warning => IconName::Loader,
        _ => IconName::Clock,
    };
    icon_sized(name, IconSize::Status, row.tone.color())
}

fn flow_rows(model: &FlowLibraryModel, on_action: &ActionHandler<FlowAction>) -> Vec<AnyElement> {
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

fn run_rows(
    model: &FlowLibraryModel,
    now_seconds: i64,
    on_action: &ActionHandler<FlowAction>,
) -> Vec<AnyElement> {
    model
        .runs()
        .rail_rows(now_seconds)
        .into_iter()
        .map(|row| {
            flow_rail_row(
                RailRowView {
                    selector: flow_rail_run_id(&row.id),
                    label: SharedString::from(
                        [row.title.as_str(), row.branch.as_str()].join(copy::FLOW_RUN_SEPARATOR),
                    ),
                    meta: Some(SharedString::from(row.started.clone())),
                    detail: None,
                    selected: row.selected,
                },
                run_icon(&row),
                action_click(on_action, FlowAction::ShowRun(row.id.clone())),
            )
            .into_any_element()
        })
        .collect()
}

fn section(
    kind: FlowSection,
    title: &'static str,
    count: usize,
    action: Option<SectionAction>,
    model: &FlowLibraryModel,
    on_action: &ActionHandler<FlowAction>,
) -> Div {
    div().flex().flex_col().flex_none().child(section_header(
        FLOW_RAIL_SECTION_PREFIX,
        kind as usize,
        title,
        count.to_string(),
        model.panes().section_open(kind),
        action_click(on_action, FlowAction::ToggleSection(kind)),
        action,
    ))
}

pub fn flow_rail(
    model: &FlowLibraryModel,
    now_seconds: i64,
    header: Div,
    search: &Entity<InputState>,
    on_action: &ActionHandler<FlowAction>,
) -> Div {
    let search_action = Rc::clone(on_action);
    let palette = theme::palette();
    let flows = flow_rows(model, on_action);
    let runs = run_rows(model, now_seconds, on_action);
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
    let run_body = if runs.is_empty() { runs_empty.into_iter().collect() } else { runs };
    surface(SurfaceVariant::Island)
        .debug_selector(|| FLOW_RAIL_SELECTOR.to_owned())
        .flex_none()
        .h_full()
        .w(px(model.panes().rail().rendered_width()))
        .child(header)
        .child(
            div()
                .flex()
                .flex_col()
                .flex_none()
                .gap_1()
                .p(px(theme::FLOW_RAIL_SEARCH_PADDING_PX))
                .child(
                    div()
                        .id(FLOW_SEARCH_ID)
                        .child(input_field(search))
                        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                            search_action(FlowAction::Focus(FlowField::Search), cx)
                        }),
                )
                .child(text_action(
                    FLOW_IMPORT_ID,
                    copy::FLOWS_IMPORT,
                    !model.pending(),
                    action_click(on_action, FlowAction::OpenImport),
                )),
        )
        .child(
            div()
                .id(FLOW_LIST_ID)
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .border_t_1()
                .border_color(rgb(palette.border))
                .child(section(
                    FlowSection::Flows,
                    copy::FLOWS_RAIL_TITLE,
                    flow_count,
                    Some(new_action),
                    model,
                    on_action,
                ))
                .children(open(FlowSection::Flows).then_some(flow_body).into_iter().flatten())
                .child(section(
                    FlowSection::Runs,
                    copy::FLOWS_RAIL_RUNS_TITLE,
                    run_count,
                    None,
                    model,
                    on_action,
                ))
                .children(open(FlowSection::Runs).then_some(run_body).into_iter().flatten()),
        )
}
