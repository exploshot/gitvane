use gpui::Div;
use gpui::prelude::*;
use shared_types::{DEPENDENCY_ECOSYSTEMS, Ecosystem};
use workspace_runtime::settings_document::{ListEdit, SettingChange, SettingEdit};

use crate::atoms::{ActionHandler, action_click, press, toggle};
use crate::copy;
use crate::element_ids::setting_control_id;
use crate::element_ids::setting_entry_row_id;
use crate::molecules::label_actions_row;
use gpui_base::v_flex;

pub fn ecosystem_editor(
    key: &'static str,
    enabled: &[Ecosystem],
    edit: &ActionHandler<SettingEdit>,
) -> Div {
    v_flex().w_full().gap_2().children(DEPENDENCY_ECOSYSTEMS.map(|ecosystem| {
        let change = SettingChange::Ecosystems(ListEdit::Toggle(ecosystem));
        label_actions_row(
            setting_entry_row_id(ecosystem.name()),
            copy::ecosystem_label(ecosystem),
            &copy::ABOUT_ECOSYSTEM,
            [toggle(
                setting_control_id(key, ecosystem.name()),
                enabled.contains(&ecosystem),
                press(action_click(edit, SettingEdit { key, change })),
            )
            .into_any_element()],
        )
    }))
}
