use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{Div, SharedString, Stateful, div, px, rgb};
use gpui_component::scroll::Scrollable;

use super::common::{ci_word, entry_rows, pull_request_trigger, stack_button, status_word};
use super::{StackCards, StackHandler};
use crate::atoms::{
    BadgeTone, IconButtonKind, IconName, IconSize, ScrollRegion, action_click, caps_title,
    count_badge, focus_ring, icon_button, icon_sized, meta_text, muted_text, press,
};
use crate::copy;
use crate::element_ids::{
    STACK_IMPORT_ID, STACK_PLAN_DRAFT_ROW_ID, STACK_PLAN_ENTRY_ID, STACK_RAIL_COLUMN_ID,
    STACK_RAIL_SELECTOR, STACK_REFRESH_ID, stack_recovery_action_id, stack_recovery_id,
    stack_row_id,
};
use crate::model::{StackAction, StackCard, StackSections};
use crate::molecules::{RailRowView, flow_rail_row, flow_rail_row_with_footer};
use crate::theme;

fn rail_buttons(sections: &StackSections, on_action: &StackHandler) -> Div {
    layout::inline(px(theme::SPACE_6_PX))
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

fn rail_list(
    sections: &StackSections,
    draft: bool,
    cards: &StackCards<'_>,
    on_action: &StackHandler,
) -> Scrollable<Div> {
    gpui_base::v_flex()
        .flex_1()
        .min_h_0()
        .scroll_y(STACK_RAIL_COLUMN_ID)
        .children(draft.then(|| draft_row(on_action)))
        .children(
            sections
                .stacks
                .iter()
                .enumerate()
                .map(|(index, card)| stack_row(index, card, cards, on_action)),
        )
}

fn stack_row(
    index: usize,
    card: &StackCard,
    cards: &StackCards<'_>,
    on_action: &StackHandler,
) -> Stateful<Div> {
    let shown = card.pull_requests.iter().take(theme::STACK_RAIL_BADGE_LIMIT);
    let rest = card.pull_requests.len().saturating_sub(theme::STACK_RAIL_BADGE_LIMIT);
    let row_id = stack_row_id(index);
    let row_focus = cards.row_focus(&row_id);
    let footer = layout::inline(layout::NORMAL)
        .children(card.sync.as_ref().map(status_word))
        .children(shown.map(|row| pull_request_trigger(row, &row_id, cards)))
        .children((rest > 0).then(|| meta_text(copy::stack_more_pull_requests(rest))))
        .children(card.ci.as_ref().map(ci_word));
    let body = flow_rail_row_with_footer(
        RailRowView {
            selector: row_id.into(),
            label: SharedString::from(card.name.clone()),
            meta: Some(SharedString::from(card.detail.clone())),
            detail: None,
            selected: card.selected,
        },
        icon_sized(IconName::Layers, IconSize::Row, BadgeTone::Neutral.color()),
        Some(footer),
        action_click(on_action, card.action),
    );
    focus_ring(body, &row_focus)
}

pub fn stack_rail(
    sections: &StackSections,
    draft: bool,
    cards: &StackCards<'_>,
    on_action: &StackHandler,
) -> Div {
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
            layout::inline(layout::NORMAL)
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
        .child(rail_list(sections, draft, cards, on_action))
        .children((!sections.stacks.is_empty()).then(|| rail_buttons(sections, on_action)))
        .child(muted_text(rail_footer(sections)))
}

fn rail_footer(sections: &StackSections) -> &'static str {
    if sections.stacks.is_empty() { copy::STACK_NO_NATIVE_STACKS } else { copy::STACK_RAIL_FOOTER }
}
