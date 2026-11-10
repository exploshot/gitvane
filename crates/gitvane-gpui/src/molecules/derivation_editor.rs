use std::rc::Rc;

use gpui::prelude::*;
use gpui::{ClickEvent, Div, Window, div};
use shared_types::ReviewDerivationRule;
use workspace_runtime::settings_document::{SettingChange, SettingEdit, SettingValue};

use crate::atoms::{muted_text, section_title, text_action};
use crate::copy;
use crate::element_ids::setting_control_id;
use crate::molecules::EditHandler;

fn without(rules: &[ReviewDerivationRule], index: usize) -> Vec<ReviewDerivationRule> {
    let mut next = rules.to_vec();
    next.remove(index);
    next
}

fn moved(rules: &[ReviewDerivationRule], index: usize, target: usize) -> Vec<ReviewDerivationRule> {
    let mut next = rules.to_vec();
    next.swap(index, target);
    next
}

fn rule_action(
    key: &'static str,
    index: usize,
    label: &'static str,
    enabled: bool,
    next: Vec<ReviewDerivationRule>,
    edit: &EditHandler,
) -> impl IntoElement {
    let edit = Rc::clone(edit);
    text_action(
        setting_control_id(key, &format!("{label}-{index}")),
        label,
        enabled,
        move |_: &ClickEvent, _: &mut Window, cx| {
            edit(
                SettingEdit {
                    key,
                    change: SettingChange::Set(SettingValue::Derivations(next.clone())),
                },
                cx,
            )
        },
    )
}

fn rule_row(
    key: &'static str,
    rules: &[ReviewDerivationRule],
    index: usize,
    edit: &EditHandler,
) -> Div {
    let rule = &rules[index];
    let last = rules.len() - 1;
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap_3()
        .child(section_title(format!(
            "{} {} {} {}",
            rule.kind.name(),
            rule.source_glob,
            copy::SETTINGS_RULE_ARROW,
            rule.derived_glob
        )))
        .child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(rule_action(
                    key,
                    index,
                    copy::SETTINGS_RULE_UP,
                    index > 0,
                    moved(rules, index, index.saturating_sub(1)),
                    edit,
                ))
                .child(rule_action(
                    key,
                    index,
                    copy::SETTINGS_RULE_DOWN,
                    index < last,
                    moved(rules, index, (index + 1).min(last)),
                    edit,
                ))
                .child(rule_action(
                    key,
                    index,
                    copy::SETTINGS_RULE_REMOVE,
                    true,
                    without(rules, index),
                    edit,
                )),
        )
}

pub fn derivation_editor(
    key: &'static str,
    rules: &[ReviewDerivationRule],
    add_field: Div,
    edit: &EditHandler,
) -> Div {
    let list = if rules.is_empty() {
        div().child(muted_text(copy::SETTINGS_RULE_NONE))
    } else {
        div()
            .flex()
            .flex_col()
            .gap_2()
            .children((0..rules.len()).map(|index| rule_row(key, rules, index, edit)))
    };
    div().flex().flex_col().gap_2().child(list).child(add_field)
}
