use std::rc::Rc;

use gpui::prelude::*;
use gpui::{Div, SharedString, div, px};

use crate::atoms::{
    ActionHandler, BadgeTone, ButtonKind, IconButtonKind, IconName, action_click, badge, button,
    heading, icon_button, muted_text,
};
use crate::copy;
use crate::element_ids::{FLOW_MORE_ID, FLOW_RUN_ID, FLOW_SELECTED_SELECTOR, flow_action_id};
use crate::model::{FlowAction, FlowLibraryModel, flow_state_name, flow_version_label};
use crate::molecules::{DropdownAlign, dropdown_host, menu_row};
use crate::theme;
use shared_types::flow::FlowSummary;

fn more_menu(
    summary: &FlowSummary,
    model: &FlowLibraryModel,
    on_action: &ActionHandler<FlowAction>,
) -> Div {
    let archive_label = if summary.archived { copy::FLOW_RESTORE } else { copy::FLOW_ARCHIVE };
    let archived = !summary.archived;
    let actions = [
        (FlowAction::Duplicate(summary.id.clone()), copy::FLOW_DUPLICATE),
        (FlowAction::SetArchived { id: summary.id.clone(), archived }, archive_label),
    ];
    let panel = div().flex().flex_col().children(actions.into_iter().map(|(action, label)| {
        menu_row(
            flow_action_id(&summary.id, label),
            label,
            !model.pending(),
            false,
            action_click(on_action, action),
        )
    }));
    let trigger = icon_button(
        FLOW_MORE_ID,
        IconName::Ellipsis,
        copy::FLOWS_MORE,
        IconButtonKind::Toggle { pressed: model.more_open() },
        action_click(on_action, FlowAction::ToggleMore),
    );
    let handler = Rc::clone(on_action);
    dropdown_host(
        trigger,
        model.more_open().then(|| panel.into_any_element()),
        theme::FLOW_MORE_MENU_WIDTH_PX,
        DropdownAlign::End,
        move |_, _, cx| handler(FlowAction::CloseMore, cx),
    )
}

pub fn flow_header(
    summary: &FlowSummary,
    model: &FlowLibraryModel,
    on_action: &ActionHandler<FlowAction>,
) -> Div {
    let run_enabled = model.record().is_some_and(|record| !record.versions.is_empty());
    let tone = if summary.archived { BadgeTone::Neutral } else { BadgeTone::Success };
    let description = model.record().map(|record| {
        muted_text(copy::flow_headline(
            record.draft.nodes.len(),
            record.draft.limits.max_parallel_agents,
        ))
    });
    div()
        .debug_selector(|| FLOW_SELECTED_SELECTOR.to_owned())
        .flex()
        .flex_none()
        .items_center()
        .justify_between()
        .gap(px(theme::FLOW_HEADER_GAP_PX))
        .child(
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .gap_1()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(theme::FLOW_HEADER_GAP_PX))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .child(heading(SharedString::from(summary.name.clone()))),
                        )
                        .child(badge(flow_state_name(summary), tone))
                        .child(badge(
                            flow_version_label(summary.latest_version),
                            BadgeTone::Neutral,
                        )),
                )
                .children(description),
        )
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(theme::FLOW_HEADER_GAP_PX))
                .child(button(
                    ButtonKind::Primary,
                    FLOW_RUN_ID,
                    copy::FLOW_RUN,
                    run_enabled,
                    action_click(on_action, FlowAction::OpenRun),
                ))
                .child(more_menu(summary, model, on_action)),
        )
}
