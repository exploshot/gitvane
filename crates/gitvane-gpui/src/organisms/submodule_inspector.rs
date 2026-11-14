use gpui::prelude::*;
use gpui::{Div, div, px, rgb};

use crate::atoms::{
    IconName, action_click, icon, muted_text, pressable, section_title, text_action, text_tooltip,
};
use crate::copy;
use crate::element_ids::{
    SUBMODULE_INSPECTOR_CLOSE_ID, SUBMODULE_INSPECTOR_SELECTOR, submodule_inspector_action_id,
    submodule_inspector_copy_id,
};
use crate::model::{InspectorField, ManagementAction, SubmoduleInspectorView};
use crate::organisms::ManagementHandler;
use crate::theme;

fn field_row(index: usize, field: &InspectorField, on_action: &ManagementHandler) -> Div {
    let copier = field.copy.as_ref().map(|oid| {
        pressable(
            div().flex_shrink_0().child(icon(IconName::Copy, theme::palette().text_muted)),
            submodule_inspector_copy_id(index),
            true,
            action_click(on_action, ManagementAction::CopyOid(index)),
        )
        .tooltip(text_tooltip(copy::hash_copy_tooltip(oid)))
    });
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(
            div()
                .w(px(theme::SUBMODULE_FIELD_LABEL_WIDTH_PX))
                .flex_shrink_0()
                .child(muted_text(field.label)),
        )
        .child(div().flex_1().min_w_0().truncate().text_sm().child(field.text.clone()))
        .children(copier)
}

pub fn submodule_inspector(view: &SubmoduleInspectorView, on_action: &ManagementHandler) -> Div {
    div()
        .debug_selector(|| SUBMODULE_INSPECTOR_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_1()
        .p_2()
        .border_1()
        .border_color(rgb(theme::palette().border))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .min_w_0()
                        .child(section_title(view.path.clone()).truncate())
                        .child(muted_text(view.subtitle.clone()).truncate()),
                )
                .child(div().flex_shrink_0().child(text_action(
                    SUBMODULE_INSPECTOR_CLOSE_ID,
                    copy::MANAGE_CLOSE,
                    true,
                    action_click(on_action, ManagementAction::CloseInspection),
                ))),
        )
        .children(
            view.fields.iter().enumerate().map(|(index, field)| field_row(index, field, on_action)),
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
        .child(muted_text(copy::SUBMODULE_INSPECTION_NOTE))
}
