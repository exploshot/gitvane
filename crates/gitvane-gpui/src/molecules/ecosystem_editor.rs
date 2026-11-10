use std::rc::Rc;

use gpui::prelude::*;
use gpui::{ClickEvent, Div, Window, div};
use shared_types::{DEPENDENCY_ECOSYSTEMS, Ecosystem};
use workspace_runtime::settings_document::{ListEdit, SettingChange, SettingEdit};

use crate::atoms::{section_title, toggle};
use crate::element_ids::setting_control_id;
use crate::molecules::EditHandler;

pub fn ecosystem_editor(key: &'static str, enabled: &[Ecosystem], edit: &EditHandler) -> Div {
    div().flex().flex_col().gap_2().children(DEPENDENCY_ECOSYSTEMS.map(|ecosystem| {
        let edit = Rc::clone(edit);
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
                            change: SettingChange::Ecosystems(ListEdit::Toggle(ecosystem)),
                        },
                        cx,
                    )
                },
            ))
    }))
}
