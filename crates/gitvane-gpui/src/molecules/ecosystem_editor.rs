use gpui::prelude::*;
use gpui::{ClickEvent, Div, Window, div};
use shared_types::{DEPENDENCY_ECOSYSTEMS, Ecosystem};

use crate::atoms::{section_title, toggle};
use crate::element_ids::setting_control_id;
use crate::molecules::EditHandler;
use workspace_runtime::settings_document::{SettingChange, SettingEdit, SettingValue};

fn toggled(enabled: &[Ecosystem], ecosystem: Ecosystem) -> Vec<Ecosystem> {
    if enabled.contains(&ecosystem) {
        enabled.iter().copied().filter(|other| *other != ecosystem).collect()
    } else {
        enabled.iter().copied().chain([ecosystem]).collect()
    }
}

pub fn ecosystem_editor(key: &'static str, enabled: &[Ecosystem], edit: &EditHandler) -> Div {
    div().flex().flex_col().gap_2().children(DEPENDENCY_ECOSYSTEMS.map(|ecosystem| {
        let edit = std::rc::Rc::clone(edit);
        let next = toggled(enabled, ecosystem);
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .child(section_title(ecosystem.name()))
            .child(toggle(
                setting_control_id(key, ecosystem.name()),
                enabled.contains(&ecosystem),
                move |_: &ClickEvent, _: &mut Window, cx| {
                    edit(
                        SettingEdit {
                            key,
                            change: SettingChange::Set(SettingValue::Ecosystems(next.clone())),
                        },
                        cx,
                    )
                },
            ))
    }))
}
