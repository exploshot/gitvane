use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{AnyElement, Div, FocusHandle};

use super::modal_overlay::{FormDialog, held_form_dialog};
use crate::atoms::{
    ActionHandler, ButtonKind, action_click, action_press, button, edit_action, secondary_button,
    text_action, text_input,
};
use crate::copy;
use crate::element_ids::{
    LAYER_BUILD_ID, LAYER_BUILD_SELECTOR, LAYER_CANCEL_ID, LAYER_DIALOG_SELECTOR, LAYER_NEW_ID,
    LAYER_REFRESH_ID, LAYER_SOURCE_ID, layer_field_id,
};
use crate::model::{LayerAction, LayerField, LayerForm, LayerSource};
use crate::molecules::{
    RowHeading, SelectState, explained_input, explained_select_row, settings_group,
};
use crate::theme;

fn field_row(form: &LayerForm, field: LayerField, on_action: &ActionHandler<LayerAction>) -> Div {
    layout::column(layout::COMPACT).child(explained_input(
        field.label(),
        field.label(),
        copy::layer_field_about(field),
        text_input(
            layer_field_id(field.label()),
            form.text(field),
            field.placeholder(),
            edit_action(on_action, move |text| LayerAction::Edit(field, text)),
        )
        .autofocus(field == LayerField::Name)
        .on_enter_action(on_action, LayerAction::Build),
    ))
}

pub fn layer_build(on_action: &ActionHandler<LayerAction>, layers: Vec<AnyElement>) -> Div {
    let actions = layout::inline(layout::LOOSE)
        .child(text_action(
            LAYER_REFRESH_ID,
            copy::LAYER_REFRESH,
            action_press(on_action, LayerAction::Refresh),
        ))
        .child(secondary_button(
            LAYER_NEW_ID,
            copy::LAYER_NEW,
            action_click(on_action, LayerAction::Open),
        ));
    settings_group(copy::LAYERS_GROUP, Some(actions.into_any_element()), layers)
        .debug_selector(|| LAYER_BUILD_SELECTOR.to_owned())
}

pub fn layer_dialog(
    form: &LayerForm,
    focus: &FocusHandle,
    on_action: &ActionHandler<LayerAction>,
) -> Option<AnyElement> {
    if !form.shown() {
        return None;
    }
    let source = explained_select_row(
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
    );
    let dialog = FormDialog {
        selector: LAYER_DIALOG_SELECTOR,
        title: copy::LAYER_NEW,
        body: layout::column(layout::NORMAL).child(
            layout::column(layout::LOOSE)
                .flex_shrink_0()
                .child(source)
                .children(form.fields().into_iter().map(|field| field_row(form, field, on_action))),
        ),
        cancel: secondary_button(
            LAYER_CANCEL_ID,
            copy::CANCEL,
            action_click(on_action, LayerAction::Cancel),
        ),
        submit: button(
            ButtonKind::Primary,
            LAYER_BUILD_ID,
            copy::LAYER_BUILD,
            action_press(on_action, LayerAction::Build),
        ),
    };
    let width = theme::FORM_DIALOG_WIDTH_PX;
    Some(held_form_dialog(dialog, width, focus, on_action, LayerAction::Cancel))
}
