use gpui::prelude::*;
use gpui::{AnyElement, Div, div};
use shared_types::ReviewDerivationRule;
use workspace_runtime::settings_document::{ListEdit, SettingChange, SettingEdit};

use crate::atoms::{ActionHandler, action_click, muted_text, text_action};
use crate::copy;
use crate::element_ids::setting_control_id;
use crate::molecules::label_actions_row;

const CONTROL_ID_SEPARATOR: &str = "-";
const RULE_TEXT_SEPARATOR: &str = " ";

fn rule_text(rule: &ReviewDerivationRule) -> String {
    [rule.kind.name(), &rule.source_glob, copy::SETTINGS_RULE_ARROW, &rule.derived_glob]
        .join(RULE_TEXT_SEPARATOR)
}

fn rule_action(
    key: &'static str,
    index: usize,
    label: &'static str,
    enabled: bool,
    list: ListEdit<ReviewDerivationRule>,
    edit: &ActionHandler<SettingEdit>,
) -> AnyElement {
    let control = [label, &index.to_string()].join(CONTROL_ID_SEPARATOR);
    let change = SettingEdit { key, change: SettingChange::Derivations(list) };
    text_action(setting_control_id(key, &control), label, enabled, action_click(edit, change))
        .into_any_element()
}

fn rule_row(
    key: &'static str,
    rules: &[ReviewDerivationRule],
    index: usize,
    edit: &ActionHandler<SettingEdit>,
) -> Div {
    let last = rules.len() - 1;
    label_actions_row(
        rule_text(&rules[index]),
        [
            rule_action(
                key,
                index,
                copy::SETTINGS_RULE_UP,
                index > 0,
                ListEdit::Swap(index, index.saturating_sub(1)),
                edit,
            ),
            rule_action(
                key,
                index,
                copy::SETTINGS_RULE_DOWN,
                index < last,
                ListEdit::Swap(index, (index + 1).min(last)),
                edit,
            ),
            rule_action(
                key,
                index,
                copy::SETTINGS_RULE_REMOVE,
                true,
                ListEdit::Remove(index),
                edit,
            ),
        ],
    )
}

pub fn derivation_editor(
    key: &'static str,
    rules: &[ReviewDerivationRule],
    add_field: Div,
    edit: &ActionHandler<SettingEdit>,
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
