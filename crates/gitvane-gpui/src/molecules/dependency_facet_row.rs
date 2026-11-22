use gpui::prelude::*;
use std::rc::Rc;

use gpui::{App, ClickEvent, Div, SharedString, Stateful, Window, div, rgb};

use crate::atoms::{
    ActionHandler, BadgeTone, IconName, IconSize, action_click, badge, count_badge, icon_sized,
    pressable,
};
use crate::copy;
use crate::element_ids::{dependencies_facet_id, dependencies_policy_id};
use crate::model::{DependencyAction, DependencyPolicyView, FacetRowView, PolicyExpiry};
use crate::theme;
use shared_types::PolicyKind;

pub fn dependency_facet_row(
    row: &FacetRowView,
    on_action: &ActionHandler<DependencyAction>,
) -> Stateful<Div> {
    let palette = theme::palette();
    let (glyph, colour) = if row.selected {
        (IconName::Check, palette.accent)
    } else {
        (IconName::Square, palette.text_muted)
    };
    let body = div()
        .flex()
        .items_center()
        .gap_2()
        .text_sm()
        .child(icon_sized(glyph, IconSize::Tiny, colour))
        .child(div().min_w_0().truncate().child(SharedString::from(row.label.clone())))
        .child(div().ml_auto().child(count_badge(row.count.to_string())));
    pressable(
        body,
        dependencies_facet_id(&format!("{:?}", row.value)),
        true,
        action_click(on_action, DependencyAction::ToggleFacet(row.value)),
    )
}

fn kind_label(kind: PolicyKind) -> &'static str {
    match kind {
        PolicyKind::Defer => copy::DEPENDENCY_POLICY_DEFER,
        PolicyKind::Skip => copy::DEPENDENCY_POLICY_SKIP,
        PolicyKind::Stay => copy::DEPENDENCY_POLICY_STAY,
        PolicyKind::Waiver => copy::DEPENDENCY_POLICY_WAIVER,
    }
}

pub fn dependency_policy_row(
    index: usize,
    policy: &DependencyPolicyView,
    on_action: &ActionHandler<DependencyAction>,
) -> Stateful<Div> {
    let palette = theme::palette();
    let (expiry, colour) = match policy.expiry {
        PolicyExpiry::DaysLeft(days) => {
            (copy::dependency_policy_days_left(days), palette.text_muted)
        }
        PolicyExpiry::Never => (copy::DEPENDENCY_POLICY_NEVER.to_owned(), palette.text_muted),
        PolicyExpiry::Expired => (copy::DEPENDENCY_POLICY_EXPIRED.to_owned(), palette.warning),
    };
    let body = div()
        .flex()
        .items_center()
        .gap_2()
        .text_sm()
        .child(badge(kind_label(policy.kind), BadgeTone::Neutral))
        .child(div().min_w_0().truncate().child(SharedString::from(policy.label.clone())))
        .child(div().ml_auto().flex_none().text_xs().text_color(rgb(colour)).child(expiry));
    let target = policy.key;
    let handler = Rc::clone(on_action);
    pressable(
        body,
        dependencies_policy_id(index),
        target.is_some(),
        move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
            if let Some(key) = target {
                handler(DependencyAction::RevealRow(key), cx);
            }
        },
    )
}
