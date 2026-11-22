use gpui::prelude::*;
use gpui::{Div, SharedString, Stateful, div, rgb};
use shared_types::PolicyKind;

use crate::atoms::{ActionHandler, BadgeTone, action_click, badge, pressable};
use crate::copy;
use crate::element_ids::dependencies_policy_id;
use crate::model::{DependencyAction, DependencyPolicyView, PolicyExpiry};
use crate::theme;

pub(super) fn kind_badge(kind: PolicyKind) -> Div {
    match kind {
        PolicyKind::Defer => badge(copy::DEPENDENCY_POLICY_DEFER, BadgeTone::Info),
        PolicyKind::Skip => badge(copy::DEPENDENCY_POLICY_SKIP, BadgeTone::Warning),
        PolicyKind::Stay => badge(copy::DEPENDENCY_POLICY_STAY, BadgeTone::Accent),
        PolicyKind::Waiver => badge(copy::DEPENDENCY_POLICY_WAIVER, BadgeTone::Success),
    }
}

pub(super) fn expiry_line(expiry: PolicyExpiry) -> (String, u32) {
    let palette = theme::palette();
    match expiry {
        PolicyExpiry::DaysLeft(days) => {
            (copy::dependency_policy_days_left(days), palette.text_muted)
        }
        PolicyExpiry::Never => (copy::DEPENDENCY_POLICY_NEVER.to_owned(), palette.text_muted),
        PolicyExpiry::Expired => (copy::DEPENDENCY_POLICY_EXPIRED.to_owned(), palette.warning),
    }
}

pub fn dependency_policy_row(
    index: usize,
    policy: &DependencyPolicyView,
    on_action: &ActionHandler<DependencyAction>,
) -> Stateful<Div> {
    let (expiry, colour) = expiry_line(policy.expiry);
    let body = div()
        .flex()
        .items_center()
        .gap_2()
        .text_sm()
        .child(kind_badge(policy.kind))
        .child(div().min_w_0().truncate().child(SharedString::from(policy.label.clone())))
        .child(div().ml_auto().flex_none().text_xs().text_color(rgb(colour)).child(expiry));
    let action = policy.key.map_or(DependencyAction::ClearFilters, DependencyAction::RevealRow);
    pressable(
        body,
        dependencies_policy_id(index),
        policy.key.is_some(),
        action_click(on_action, action),
    )
}
