use gpui::prelude::*;
use gpui::{AnyElement, Div, ScrollHandle, px};

use crate::atoms::{ActionHandler, SurfaceVariant, action_click, surface};
use crate::copy;
use crate::element_ids::{
    FLOW_TAB_DESIGNER_ID, FLOW_TAB_RUNS_ID, FLOW_WORKSPACE_EMPTY_SELECTOR, FLOW_WORKSPACE_SELECTOR,
};
use crate::model::{FlowAction, FlowLibraryModel, FlowTab};
use crate::molecules::{CentreTabView, centre_bar, centre_tab, empty_state, tab_track};
use crate::organisms::flow_designer::{FlowDesigner, flow_designer};
use crate::organisms::flow_forms::flow_forms;
use crate::organisms::flow_header::flow_header;
use crate::organisms::flow_palette::flow_palette;
use crate::organisms::flow_runs::flow_runs;
use crate::theme;
use gpui_base::v_flex;
use shared_types::flow::FlowSummary;

fn tabs(active: FlowTab, on_action: &ActionHandler<FlowAction>) -> AnyElement {
    let entries = [
        (FLOW_TAB_DESIGNER_ID, copy::FLOW_TAB_DESIGNER, FlowTab::Designer),
        (FLOW_TAB_RUNS_ID, copy::FLOW_TAB_RUNS, FlowTab::Runs),
    ];
    let views = entries
        .into_iter()
        .map(|(id, label, tab)| {
            centre_tab(
                &CentreTabView { id, label, count: None, tone: None, selected: tab == active },
                action_click(on_action, FlowAction::SelectTab(tab)),
            )
            .into_any_element()
        })
        .collect();
    centre_bar(vec![tab_track(views).into_any_element()], vec![]).into_any_element()
}

fn selected_body(
    model: &FlowLibraryModel,
    summary: &FlowSummary,
    now_seconds: i64,
    designer: &FlowDesigner<'_>,
    runs_scroll: &ScrollHandle,
    on_action: &ActionHandler<FlowAction>,
) -> Vec<AnyElement> {
    let tab = model.runs().tab();
    let body = match tab {
        FlowTab::Designer => model.working().map(|definition| {
            v_flex()
                .flex_1()
                .min_h_0()
                .gap_3()
                .child(flow_palette(on_action))
                .child(flow_designer(designer, definition, model))
                .into_any_element()
        }),
        FlowTab::Runs => {
            Some(flow_runs(model, now_seconds, runs_scroll, on_action).into_any_element())
        }
    };
    [
        Some(flow_header(summary, model, on_action).into_any_element()),
        Some(tabs(tab, on_action)),
        body,
    ]
    .into_iter()
    .flatten()
    .collect()
}

pub fn flow_workspace(
    model: &FlowLibraryModel,
    now_seconds: i64,
    designer: &FlowDesigner<'_>,
    runs_scroll: &ScrollHandle,
    on_action: &ActionHandler<FlowAction>,
) -> Div {
    let body = match model.selected() {
        Some(summary) => {
            selected_body(model, summary, now_seconds, designer, runs_scroll, on_action)
        }
        None => vec![
            empty_state(copy::FLOWS_SELECT_PROMPT, None, FLOW_WORKSPACE_EMPTY_SELECTOR)
                .into_any_element(),
        ],
    };
    surface(SurfaceVariant::Island)
        .debug_selector(|| FLOW_WORKSPACE_SELECTOR.to_owned())
        .flex_1()
        .min_w_0()
        .h_full()
        .gap_3()
        .p(px(theme::SPACE_16_PX))
        .children(flow_forms(model, on_action))
        .children(body)
}
