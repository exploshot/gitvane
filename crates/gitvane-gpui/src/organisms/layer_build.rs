use gpui::prelude::*;
use gpui::{Div, div};

use crate::atoms::{ActionHandler, action_click, muted_text, text_action};
use crate::copy;
use crate::element_ids::{
    LAYER_BUILD_ID, LAYER_BUILD_SELECTOR, LAYER_REFRESH_ID, LAYER_SOURCE_ID, layer_field_id,
};
use crate::model::{LayerAction, LayerField, LayerForm};
use crate::molecules::{cycle_row, labeled_input};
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

pub fn layer_build(form: &LayerForm, on_action: &ActionHandler<LayerAction>) -> Div {
    div()
        .debug_selector(|| LAYER_BUILD_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_3()
        .pb_4()
        .child(muted_text(copy::LAYER_DISCLAIMER))
        .child(cycle_row(
            LAYER_SOURCE_ID,
            copy::LAYER_SOURCE,
            form.source_label(),
            action_click(on_action, LayerAction::CycleSource),
        ))
        .children(form.fields().map(|field| field_row(form, field, on_action)))
        .child(
            div()
                .flex()
                .gap_3()
                .child(text_action(
                    LAYER_BUILD_ID,
                    copy::LAYER_BUILD,
                    true,
                    action_click(on_action, LayerAction::Build),
                ))
                .child(text_action(
                    LAYER_REFRESH_ID,
                    copy::LAYER_REFRESH,
                    true,
                    action_click(on_action, LayerAction::Refresh),
                )),
        )
}
