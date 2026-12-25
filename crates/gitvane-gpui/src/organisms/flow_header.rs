use std::rc::Rc;

use gpui::prelude::*;
use gpui::{Div, SharedString, div, px};

use crate::atoms::{
    ActionHandler, BadgeTone, ButtonKind, IconButtonKind, IconName, action_click, action_press,
    action_press_if, badge, button, heading, icon_button, muted_text,
};
use crate::copy;
use crate::element_ids::{
    FLOW_DISCARD_ID, FLOW_MORE_ID, FLOW_RUN_ID, FLOW_SAVE_DRAFT_ID, FLOW_SAVE_VERSION_ID,
    FLOW_SELECTED_SELECTOR, FLOW_UNSAVED_SELECTOR, FLOW_VALID_SELECTOR, FLOW_VALIDATE_ID,
    flow_action_id,
};
use crate::model::{FlowAction, FlowLibraryModel, flow_state_name, flow_version_label};
use crate::molecules::{DropdownAlign, dropdown_host, menu_row, open_on_arrows};
use crate::theme;
use gpui_base::{h_flex, v_flex};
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
    let panel = v_flex().children(actions.into_iter().map(|(action, label)| {
        menu_row(
            flow_action_id(&summary.id, label),
            label,
            false,
            action_press_if(!model.pending(), on_action, action),
        )
    }));
    let trigger = icon_button(
        FLOW_MORE_ID,
        IconName::Ellipsis,
        copy::FLOWS_MORE,
        IconButtonKind::Toggle { pressed: model.more_open() },
        action_press(on_action, FlowAction::ToggleMore),
    );
    let opener = action_click(on_action, FlowAction::ToggleMore);
    let trigger = open_on_arrows(trigger, model.more_open(), opener);
    let handler = Rc::clone(on_action);
    dropdown_host(
        FLOW_MORE_ID,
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
    let run_enabled =
        !model.dirty() && model.record().is_some_and(|record| !record.versions.is_empty());
    let tone = if summary.archived { BadgeTone::Neutral } else { BadgeTone::Success };
    let description = model.working().map(|definition| {
        muted_text(copy::flow_headline(
            definition.nodes.len(),
            definition.limits.max_parallel_agents,
        ))
    });
    let edit_enabled = model.record().is_some() && !model.pending();
    h_flex()
        .debug_selector(|| FLOW_SELECTED_SELECTOR.to_owned())
        .flex_none()
        .justify_between()
        .gap(px(theme::SPACE_8_PX))
        .child(
            v_flex()
                .min_w_0()
                .gap_1()
                .child(
                    h_flex()
                        .gap(px(theme::SPACE_8_PX))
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
                        ))
                        .children(model.dirty().then(|| {
                            div()
                                .debug_selector(|| FLOW_UNSAVED_SELECTOR.to_owned())
                                .child(badge(copy::FLOW_UNSAVED, BadgeTone::Warning))
                        }))
                        .children(model.validated().then(|| {
                            div()
                                .debug_selector(|| FLOW_VALID_SELECTOR.to_owned())
                                .child(badge(copy::FLOW_VALID, BadgeTone::Success))
                        })),
                )
                .children(description),
        )
        .child(
            h_flex()
                .flex_none()
                .gap(px(theme::SPACE_8_PX))
                .child(button(
                    ButtonKind::Secondary,
                    FLOW_DISCARD_ID,
                    copy::FLOW_DISCARD,
                    action_press_if(
                        edit_enabled && (model.dirty() || model.yaml_unapplied()),
                        on_action,
                        FlowAction::Discard,
                    ),
                ))
                .child(button(
                    ButtonKind::Secondary,
                    FLOW_VALIDATE_ID,
                    copy::FLOW_VALIDATE,
                    action_press_if(edit_enabled, on_action, FlowAction::Validate),
                ))
                .child(button(
                    ButtonKind::Secondary,
                    FLOW_SAVE_DRAFT_ID,
                    copy::FLOW_SAVE_DRAFT,
                    action_press_if(model.can_save_draft(), on_action, FlowAction::SaveDraft),
                ))
                .child(button(
                    ButtonKind::Secondary,
                    FLOW_SAVE_VERSION_ID,
                    copy::FLOW_SAVE_VERSION,
                    action_press_if(model.can_save_version(), on_action, FlowAction::SaveVersion),
                ))
                .child(button(
                    ButtonKind::Primary,
                    FLOW_RUN_ID,
                    copy::FLOW_RUN,
                    action_press_if(run_enabled, on_action, FlowAction::OpenRun),
                ))
                .child(more_menu(summary, model, on_action)),
        )
}
