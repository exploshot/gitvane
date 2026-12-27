use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{AnyElement, Div, SharedString, div};

use crate::atoms::{
    ActionHandler, ButtonKind, action_press, button, edit_action, muted_text, text_action,
    text_input,
};
use crate::copy;
use crate::element_ids::{
    LAYER_BUILD_ID, LAYER_BUILD_SELECTOR, LAYER_REFRESH_ID, LAYER_SOURCE_ID, layer_field_id,
};
use crate::model::{LayerAction, LayerField, LayerForm, LayerSource};
use crate::molecules::{
    RowHeading, SelectState, explained_input, explained_select_row, settings_group, settings_groups,
};

fn field_row(form: &LayerForm, field: LayerField, on_action: &ActionHandler<LayerAction>) -> Div {
    layout::column(layout::COMPACT)
        .child(explained_input(
            field.label(),
            field.label(),
            copy::layer_field_about(field),
            text_input(
                layer_field_id(field.label()),
                form.text(field),
                field.placeholder(),
                edit_action(on_action, move |text| LayerAction::Edit(field, text)),
            )
            .on_enter_action(on_action, LayerAction::Build),
        ))
        .children(field.hint().map(muted_text))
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
            [div()
                .py_3()
                .child(explained_select_row(
                    LAYER_SOURCE_ID,
                    RowHeading::new(copy::LAYER_SOURCE, &copy::ABOUT_LAYER_SOURCE),
                    form.source_label(),
                    SelectState { open: form.source_menu(), enabled: true },
                    LayerAction::SetSourceMenu,
                    LayerSource::ALL
                        .iter()
                        .map(|source| (source.label(), LayerAction::PickSource(*source)))
                        .collect(),
                    on_action,
                ))
                .into_any_element()],
        )
        .into_any_element(),
        settings_group(
            copy::LAYER_NEW,
            None,
            None,
            form.fields()
                .into_iter()
                .map(|field| {
                    div().py_3().child(field_row(form, field, on_action)).into_any_element()
                })
                .chain([div()
                    .py_3()
                    .flex()
                    .child(button(
                        ButtonKind::Primary,
                        LAYER_BUILD_ID,
                        copy::LAYER_BUILD,
                        action_press(on_action, LayerAction::Build),
                    ))
                    .into_any_element()]),
        )
        .into_any_element(),
        settings_group(
            copy::LAYERS_GROUP,
            None,
            Some(
                text_action(
                    LAYER_REFRESH_ID,
                    copy::LAYER_REFRESH,
                    action_press(on_action, LayerAction::Refresh),
                )
                .into_any_element(),
            ),
            layers,
        )
        .into_any_element(),
    ])
    .debug_selector(|| LAYER_BUILD_SELECTOR.to_owned())
}
