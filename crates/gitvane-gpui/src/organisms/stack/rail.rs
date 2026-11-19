use gpui::prelude::*;
use gpui::{Div, FontWeight, SharedString, Stateful, div, px, rgb};

use super::StackHandler;
use super::common::{entry_rows, stack_button};
use crate::atoms::{
    BadgeTone, IconButtonKind, IconName, IconSize, SurfaceVariant, action_click, caps_title,
    count_badge, icon_button, icon_sized, muted_text, surface, text_action,
};
use crate::copy;
use crate::element_ids::{
    STACK_CREATE_ID, STACK_IMPORT_ID, STACK_RAIL_COLUMN_ID, STACK_RAIL_SELECTOR,
    STACK_RECOVERY_SELECTOR, STACK_RECOVERY_TOGGLE_ID, STACK_REFRESH_ID, stack_recovery_action_id,
    stack_recovery_id, stack_row_id,
};
use crate::model::{StackAction, StackCard, StackSections};
use crate::molecules::{RailRowView, flow_rail_row};
use crate::theme;

fn rail_buttons(sections: &StackSections, on_action: &StackHandler) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(theme::STACK_RAIL_BUTTON_GAP_PX))
        .child(
            stack_button(
                STACK_CREATE_ID,
                copy::STACK_ACTION_CREATE,
                true,
                action_click(on_action, StackAction::OpenCreate),
            )
            .flex_1(),
        )
        .children(sections.empty.can_import.then(|| {
            stack_button(
                STACK_IMPORT_ID,
                copy::STACK_ACTION_IMPORT,
                true,
                action_click(on_action, StackAction::OpenImport),
            )
            .flex_1()
        }))
}

fn recovery_banner(line: &str, shown: bool, on_action: &StackHandler) -> Div {
    let palette = theme::palette();
    surface(SurfaceVariant::Standard)
        .debug_selector(|| STACK_RECOVERY_SELECTOR.to_owned())
        .flex()
        .items_start()
        .gap_2()
        .p_2()
        .child(icon_sized(IconName::Clock, IconSize::Row, palette.warning))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap_1()
                .text_sm()
                .child(div().font_weight(FontWeight::SEMIBOLD).child(copy::STACK_RECOVERY_HEADING))
                .child(muted_text(line.to_owned()))
                .child(text_action(
                    STACK_RECOVERY_TOGGLE_ID,
                    if shown { copy::STACK_RECOVERY_HIDE } else { copy::STACK_RECOVERY_REVIEW },
                    true,
                    action_click(on_action, StackAction::ToggleRecoveries),
                )),
        )
}

fn rail_list(sections: &StackSections, on_action: &StackHandler) -> Stateful<Div> {
    div()
        .id(STACK_RAIL_COLUMN_ID)
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .children(
            sections
                .stacks
                .iter()
                .enumerate()
                .map(|(index, card)| stack_row(index, card, on_action)),
        )
}

fn stack_row(index: usize, card: &StackCard, on_action: &StackHandler) -> Stateful<Div> {
    let tone = match &card.status {
        Some(status) => status.tone,
        None => BadgeTone::Neutral,
    };
    flow_rail_row(
        RailRowView {
            selector: stack_row_id(index).into(),
            label: SharedString::from(card.name.clone()),
            meta: card.status.as_ref().map(|status| SharedString::from(status.label.clone())),
            detail: Some(SharedString::from(card.detail.clone())),
            selected: card.selected,
        },
        icon_sized(IconName::Layers, IconSize::Row, tone.color()),
        action_click(on_action, card.action),
    )
}

pub fn stack_rail(sections: &StackSections, on_action: &StackHandler) -> Div {
    div()
        .debug_selector(|| STACK_RAIL_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_2()
        .flex_none()
        .w(px(theme::STACK_RAIL_WIDTH_PX))
        .h_full()
        .min_h_0()
        .border_r_1()
        .border_color(rgb(theme::palette().border))
        .pr_2()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(caps_title(copy::STACK_RAIL_TITLE))
                .child(div().flex_1())
                .child(count_badge(sections.stacks.len().to_string()))
                .child(icon_button(
                    STACK_REFRESH_ID,
                    IconName::RefreshCw,
                    copy::STACK_REFRESH,
                    IconButtonKind::Compact { enabled: true },
                    action_click(on_action, StackAction::Refresh),
                )),
        )
        .children(
            sections
                .recovery
                .as_deref()
                .map(|line| recovery_banner(line, sections.show_recoveries, on_action)),
        )
        .children(entry_rows(
            &sections.recoveries,
            stack_recovery_id,
            stack_recovery_action_id,
            on_action,
        ))
        .child(rail_list(sections, on_action))
        .children((!sections.stacks.is_empty()).then(|| rail_buttons(sections, on_action)))
}
