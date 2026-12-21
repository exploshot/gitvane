use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{Div, SharedString, Stateful, div, rgb};
use shared_types::PolicyKind;

use crate::atoms::{ActionHandler, BadgeTone, action_click, badge, press, pressable};
use crate::copy;
use crate::element_ids::dependencies_policy_id;
use crate::model::{DependencyAction, DependencyPolicyView, PolicyExpiry};
use crate::theme::{self, ThemeStyle};

fn kind_badge(kind: PolicyKind) -> Div {
    match kind {
        PolicyKind::Defer => badge(copy::DEPENDENCY_POLICY_DEFER, BadgeTone::Info),
        PolicyKind::Skip => badge(copy::DEPENDENCY_POLICY_SKIP, BadgeTone::Accent),
        PolicyKind::Stay => badge(copy::DEPENDENCY_POLICY_STAY, BadgeTone::Accent),
        PolicyKind::Waiver => badge(copy::DEPENDENCY_POLICY_WAIVER, BadgeTone::Danger),
    }
}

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

pub(super) fn policy_header(kind: PolicyKind, label: &str, expiry: PolicyExpiry) -> Div {
    let (expiry, colour) = expiry_line(expiry);
    layout::inline(layout::NORMAL)
        .type_primary()
        .child(kind_badge(kind))
        .child(div().min_w_0().truncate().child(SharedString::from(label.to_owned())))
        .child(div().ml_auto().flex_none().type_secondary().text_color(rgb(colour)).child(expiry))
}

pub fn dependency_policy_row(
    index: usize,
    policy: &DependencyPolicyView,
    on_action: &ActionHandler<DependencyAction>,
) -> Stateful<Div> {
    let body = policy_header(policy.kind, &policy.label, policy.expiry);
    let id = dependencies_policy_id(index);
    match policy.key {
        Some(key) => {
            pressable(body, id, press(action_click(on_action, DependencyAction::RevealRow(key))))
        }
        None => pressable(body, id, None),
    }
}
