use gpui::prelude::*;
use gpui::{Div, div};
use shared_types::{DEPENDENCY_ECOSYSTEMS, Ecosystem};
use workspace_runtime::settings_document::{ListEdit, SettingChange, SettingEdit};

use crate::atoms::{action_click, toggle};
use crate::element_ids::setting_control_id;
use crate::molecules::{EditHandler, label_actions_row};

pub fn ecosystem_editor(key: &'static str, enabled: &[Ecosystem], edit: &EditHandler) -> Div {
    div().flex().flex_col().gap_2().children(DEPENDENCY_ECOSYSTEMS.map(|ecosystem| {
        let change = SettingChange::Ecosystems(ListEdit::Toggle(ecosystem));
        label_actions_row(
            ecosystem.name(),
            [toggle(
                setting_control_id(key, ecosystem.name()),
                enabled.contains(&ecosystem),
                action_click(edit, SettingEdit { key, change }),
            )
            .into_any_element()],
        )
    }))
}
