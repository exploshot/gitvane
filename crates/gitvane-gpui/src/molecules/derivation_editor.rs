use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{AnyElement, Div, SharedString, div};
use shared_types::ReviewDerivationRule;
use workspace_runtime::settings_document::{ListEdit, SettingChange, SettingEdit};

use crate::atoms::{ActionHandler, action_click, muted_text, press_if, text_action};
use crate::copy;
use crate::element_ids::setting_control_id;

const CONTROL_ID_SEPARATOR: &str = "-";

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
    text_action(
        setting_control_id(key, &control),
        label,
        press_if(enabled, action_click(edit, change)),
    )
    .into_any_element()
}

fn rule_cell(text: impl Into<SharedString>) -> Div {
    layout::flexible().truncate().child(muted_text(text))
}

fn rule_columns(cells: [SharedString; 3], trailing: Option<Div>) -> Div {
    layout::inline(layout::LOOSE).children(cells.map(rule_cell)).children(trailing)
}

fn rule_row(
    key: &'static str,
    rules: &[ReviewDerivationRule],
    index: usize,
    edit: &ActionHandler<SettingEdit>,
) -> Div {
    let last = rules.len() - 1;
    let rule = &rules[index];
    rule_columns(
        [
            rule.kind.name().into(),
            rule.source_glob.clone().into(),
            rule.derived_glob.clone().into(),
        ],
        Some(layout::inline(layout::LOOSE).children([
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
            rule_action(key, index, copy::ACTION_REMOVE, true, ListEdit::Remove(index), edit),
        ])),
    )
}

pub fn derivation_editor(
    key: &'static str,
    rules: &[ReviewDerivationRule],
    add_field: Div,
    add_button: AnyElement,
    edit: &ActionHandler<SettingEdit>,
) -> Div {
    let list = if rules.is_empty() {
        layout::column(layout::COMPACT).child(muted_text(copy::SETTINGS_RULE_NONE))
    } else {
        layout::column(layout::NORMAL)
            .child(rule_columns(
                [
                    copy::SETTINGS_RULE_KIND.into(),
                    copy::SETTINGS_RULE_SOURCE.into(),
                    copy::SETTINGS_RULE_DERIVED.into(),
                ],
                None,
            ))
            .children((0..rules.len()).map(|index| rule_row(key, rules, index, edit)))
    };
    layout::column(layout::NORMAL)
        .min_w_0()
        .child(list)
        .child(
            layout::inline(layout::NORMAL)
                .child(layout::flexible().child(add_field))
                .child(div().flex_shrink_0().child(add_button)),
        )
        .child(muted_text(copy::SETTINGS_RULE_EXAMPLE))
}
