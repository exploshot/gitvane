use gpui::prelude::*;
use gpui::{Div, SharedString, div, rgb};

use super::dependency_policy_row::kind_badge;
use crate::atoms::{ActionHandler, ButtonKind, action_click, button, meta_text, muted_text};
use crate::copy;
use crate::element_ids::{dependency_policy_extend_id, dependency_policy_remove_id};
use crate::model::{DependencyAction, PolicyCardView, PolicyExpiry};
use crate::theme;

fn expiry_line(expiry: PolicyExpiry) -> (String, u32) {
    let palette = theme::palette();
    match expiry {
        PolicyExpiry::DaysLeft(days) => {
            (copy::dependency_policy_days_left(days), palette.text_muted)
        }
        PolicyExpiry::Never => (copy::DEPENDENCY_POLICY_NEVER.to_owned(), palette.text_muted),
        PolicyExpiry::Expired => (copy::DEPENDENCY_POLICY_EXPIRED.to_owned(), palette.warning),
    }
}

pub fn dependency_policy_card(
    card: &PolicyCardView,
    on_action: &ActionHandler<DependencyAction>,
) -> Div {
    let (expiry, colour) = expiry_line(card.expiry);
    let palette = theme::palette();
    div()
        .flex()
        .flex_col()
        .gap_1()
        .p_2()
        .rounded_md()
        .border_1()
        .border_color(rgb(palette.border))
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
        .child(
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
                )),
        )
}
