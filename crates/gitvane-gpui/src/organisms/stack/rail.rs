use gpui::prelude::*;
use gpui::{Div, SharedString, Stateful, div, px, rgb};

use super::StackHandler;
use super::common::{entry_rows, stack_button};
use crate::atoms::{
    BadgeTone, IconButtonKind, IconName, IconSize, action_click, caps_title, count_badge,
    icon_button, icon_sized, muted_text, press,
};
use crate::copy;
use crate::element_ids::{
    STACK_IMPORT_ID, STACK_PLAN_DRAFT_ROW_ID, STACK_PLAN_ENTRY_ID, STACK_RAIL_COLUMN_ID,
    STACK_RAIL_SELECTOR, STACK_REFRESH_ID, stack_recovery_action_id, stack_recovery_id,
    stack_row_id,
};
use crate::model::{StackAction, StackCard, StackSections};
use crate::molecules::{RailRowView, flow_rail_row};
use crate::theme;

fn rail_buttons(sections: &StackSections, on_action: &StackHandler) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(theme::SPACE_6_PX))
        .child(
            stack_button(
                STACK_PLAN_ENTRY_ID,
                copy::STACK_ACTION_PLAN,
                press(action_click(on_action, StackAction::OpenPlan)),
            )
            .flex_1(),
        )
        .children(sections.empty.can_import.then(|| {
            stack_button(
                STACK_IMPORT_ID,
                copy::STACK_ACTION_IMPORT,
                press(action_click(on_action, StackAction::OpenImport)),
            )
            .flex_1()
        }))
}

fn draft_row(on_action: &StackHandler) -> Stateful<Div> {
    flow_rail_row(
        RailRowView {
            selector: STACK_PLAN_DRAFT_ROW_ID.into(),
            label: copy::STACK_PLAN_DRAFT_ROW.into(),
            meta: Some(copy::STACK_PLAN_SAVED_BADGE.into()),
            detail: None,
            selected: false,
        },
        icon_sized(IconName::Layers, IconSize::Row, BadgeTone::Accent.color()),
        action_click(on_action, StackAction::OpenPlan),
    )
}

fn rail_list(sections: &StackSections, draft: bool, on_action: &StackHandler) -> Stateful<Div> {
    div()
        .id(STACK_RAIL_COLUMN_ID)
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .children(draft.then(|| draft_row(on_action)))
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

pub fn stack_rail(sections: &StackSections, draft: bool, on_action: &StackHandler) -> Div {
    div()
        .debug_selector(|| STACK_RAIL_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_2()
        .flex_none()
        .w(px(theme::PANE_NAV_DEFAULT_PX))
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
                    IconButtonKind::Compact,
                    press(action_click(on_action, StackAction::Refresh)),
                )),
        )
        .children(entry_rows(
            &sections.recoveries,
            stack_recovery_id,
            stack_recovery_action_id,
            on_action,
        ))
        .child(rail_list(sections, draft, on_action))
        .children((!sections.stacks.is_empty()).then(|| rail_buttons(sections, on_action)))
        .child(div().mt_auto().child(muted_text(rail_footer(sections))))
}

fn rail_footer(sections: &StackSections) -> SharedString {
    match sections.stacks.len() {
        0 => copy::stack_native_count(0).into(),
        _ => copy::STACK_RAIL_FOOTER.into(),
    }
}
