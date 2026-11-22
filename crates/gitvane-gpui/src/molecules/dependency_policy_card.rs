use gpui::prelude::*;
use gpui::{Div, SharedString, div, rgb};
use shared_types::PolicyKind;

use super::dependency_policy_row::{expiry_line, kind_badge};
use crate::atoms::{ActionHandler, ButtonKind, action_click, button, meta_text, muted_text};
use crate::copy;
use crate::element_ids::{dependency_policy_extend_id, dependency_policy_remove_id};
use crate::model::{DependencyAction, PolicyCardView};
use crate::theme;

fn card_actions(card: &PolicyCardView, on_action: &ActionHandler<DependencyAction>) -> Div {
    if card.kind == PolicyKind::Waiver {
        return div().child(meta_text(copy::DEPENDENCY_POLICY_WAIVER_BOUND));
    }
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(button(
            ButtonKind::Secondary,
            dependency_policy_extend_id(card.index),
            copy::DEPENDENCY_POLICY_EXTEND,
            card.extendable,
            action_click(on_action, DependencyAction::ExtendPolicy(card.index)),
        ))
        .child(button(
            ButtonKind::Danger,
            dependency_policy_remove_id(card.index),
            copy::DEPENDENCY_POLICY_REMOVE,
            true,
            action_click(on_action, DependencyAction::RemovePolicy(card.index)),
        ))
}

pub fn dependency_policy_card(
    card: &PolicyCardView,
    on_action: &ActionHandler<DependencyAction>,
) -> Div {
    let (expiry, colour) = expiry_line(card.expiry);
    div()
        .flex()
        .flex_col()
        .gap_1()
        .p_2()
        .rounded_md()
        .border_1()
        .border_color(rgb(theme::palette().border))
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .text_sm()
                .child(kind_badge(card.kind))
                .child(div().min_w_0().truncate().child(SharedString::from(card.headline.clone())))
                .child(div().ml_auto().flex_none().text_xs().text_color(rgb(colour)).child(expiry)),
        )
        .child(muted_text(SharedString::from(card.reason.clone())))
        .child(meta_text(SharedString::from(card.meta.clone())))
        .child(card_actions(card, on_action))
}
