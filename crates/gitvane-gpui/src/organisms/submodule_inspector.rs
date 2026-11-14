use gpui::prelude::*;
use gpui::{Div, div, rgb};

use crate::atoms::{IconName, action_click, muted_text, text_action};
use crate::copy;
use crate::element_ids::{
    SUBMODULE_INSPECTOR_CLOSE_ID, SUBMODULE_INSPECTOR_SELECTOR, submodule_inspector_action_id,
    submodule_inspector_copy_id,
};
use crate::model::{InspectorField, ManagementAction, SubmoduleInspectorView};
use crate::molecules::{hash_copy_button, inspector_field_row, panel_header};
use crate::organisms::ManagementHandler;
use crate::theme;

fn field_row(index: usize, field: &InspectorField, on_action: &ManagementHandler) -> Div {
    let copier = field.copy.as_ref().map(|oid| {
        hash_copy_button(
            submodule_inspector_copy_id(index),
            oid,
            IconName::Copy,
            action_click(on_action, ManagementAction::CopyOid(index)),
        )
    });
    inspector_field_row(field.label, field.value.clone(), copier)
}

pub fn submodule_inspector(view: &SubmoduleInspectorView, on_action: &ManagementHandler) -> Div {
    div()
        .debug_selector(|| SUBMODULE_INSPECTOR_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_1()
        .border_1()
        .border_color(rgb(theme::palette().border))
        .child(panel_header(view.path.clone()).child(text_action(
            SUBMODULE_INSPECTOR_CLOSE_ID,
            copy::MANAGE_CLOSE,
            true,
            action_click(on_action, ManagementAction::CloseInspection),
        )))
        .child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .px_4()
                .pb_3()
                .child(muted_text(view.subtitle.clone()).truncate())
                .children(
                    view.fields
                        .iter()
                        .enumerate()
                        .map(|(index, field)| field_row(index, field, on_action)),
                )
                .child(div().flex().flex_wrap().gap_2().children(view.actions.iter().map(
                    |(action, label)| {
                        div().flex_shrink_0().child(text_action(
                            submodule_inspector_action_id(label),
                            *label,
                            true,
                            action_click(on_action, *action),
                        ))
                    },
                )))
                .child(muted_text(copy::SUBMODULE_INSPECTION_NOTE)),
        )
}
