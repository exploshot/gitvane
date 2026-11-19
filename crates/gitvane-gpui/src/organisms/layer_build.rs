use gpui::prelude::*;
use gpui::{AnyElement, Div, SharedString, div};

use crate::atoms::{ActionHandler, action_click, muted_text, text_action};
use crate::copy;
use crate::element_ids::{
    LAYER_BUILD_ID, LAYER_BUILD_SELECTOR, LAYER_REFRESH_ID, LAYER_SOURCE_ID, layer_field_id,
};
use crate::model::{LayerAction, LayerField, LayerForm};
use crate::molecules::{cycle_row, labeled_input, settings_group, settings_groups};
use crate::theme;

fn field_row(form: &LayerForm, field: LayerField, on_action: &ActionHandler<LayerAction>) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(labeled_input(
            layer_field_id(field.label()),
            field.label(),
            form.text(field),
            field.placeholder(),
            form.focused() == Some(field),
            theme::FIELD_MIN_HEIGHT_PX,
            action_click(on_action, LayerAction::Focus(field)),
        ))
        .children(field.hint().map(muted_text))
}

fn layer_action(
    id: &'static str,
    label: &'static str,
    action: LayerAction,
    on_action: &ActionHandler<LayerAction>,
) -> AnyElement {
    text_action(id, label, true, action_click(on_action, action)).into_any_element()
}

pub fn layer_build(
    form: &LayerForm,
    on_action: &ActionHandler<LayerAction>,
    layers: Vec<AnyElement>,
) -> Div {
    settings_groups([
        settings_group(
            copy::LAYER_SOURCE,
            Some(SharedString::from(copy::LAYER_DISCLAIMER)),
            None,
            [cycle_row(
                LAYER_SOURCE_ID,
                copy::LAYER_SOURCE,
                form.source_label(),
                action_click(on_action, LayerAction::CycleSource),
            )
            .into_any_element()],
        )
        .into_any_element(),
        settings_group(
            copy::LAYER_NEW,
            None,
            Some(layer_action(LAYER_BUILD_ID, copy::LAYER_BUILD, LayerAction::Build, on_action)),
            form.fields().map(|field| {
                div().py_3().child(field_row(form, field, on_action)).into_any_element()
            }),
        )
        .into_any_element(),
        settings_group(
            copy::LAYERS_GROUP,
            None,
            Some(layer_action(
                LAYER_REFRESH_ID,
                copy::LAYER_REFRESH,
                LayerAction::Refresh,
                on_action,
            )),
            layers,
        )
        .into_any_element(),
    ])
    .debug_selector(|| LAYER_BUILD_SELECTOR.to_owned())
}
