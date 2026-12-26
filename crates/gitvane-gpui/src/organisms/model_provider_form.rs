use gpui::prelude::*;
use gpui::{AnyElement, Div, FocusHandle, px};

use super::modal_overlay::{FormDialog, form_dialog};
use crate::atoms::{
    ActionHandler, ButtonKind, action_click, button, edit_action, muted_text, press, press_if,
    section_title, stepper, text_action, text_input,
};
use crate::copy;
use crate::element_ids::{
    MODEL_ADD_SUBMIT_ID, MODEL_ADD_TOGGLE_ID, MODEL_CANCEL_ID, MODEL_CONCURRENCY_KEY,
    MODEL_FORM_ID, MODEL_LANE_ID, MODEL_REMOVE_CONFIRMATION, model_field_id,
};
use crate::model::{ModelField, ModelForm, ModelFormAction, ModelLane};
use crate::molecules::content_layout as layout;
use crate::molecules::{
    SelectState, label_actions_row, labeled_input, select_row, settings_row_frame,
};
use crate::organisms::discard_confirmation;
use crate::organisms::scrim_modal;
use crate::theme;

fn field_row(
    form: &ModelForm,
    field: ModelField,
    on_action: &ActionHandler<ModelFormAction>,
) -> Div {
    let label = field.label();
    let id = model_field_id(label);
    let input = text_input(
        id.clone(),
        form.text(field),
        field.placeholder(),
        edit_action(on_action, move |text| ModelFormAction::Edit(field, text)),
    )
    .autofocus(form.fields().first() == Some(&field))
    .on_enter_action(on_action, ModelFormAction::Submit);
    if field == ModelField::Key {
        labeled_input(label, crate::molecules::secret_input(id, form.text(field), input))
    } else {
        labeled_input(label, input)
    }
}

fn remove_confirmation(label: &str, on_action: &ActionHandler<ModelFormAction>) -> AnyElement {
    scrim_modal(discard_confirmation(
        MODEL_REMOVE_CONFIRMATION,
        copy::MODEL_REMOVE_TITLE,
        label,
        copy::MODEL_REMOVE_WARNING,
        copy::MODEL_REMOVE_CONFIRM,
        Box::new(action_click(on_action, ModelFormAction::Submit)),
        Box::new(action_click(on_action, ModelFormAction::Cancel)),
    ))
}

fn concurrency_row(form: &ModelForm, on_action: &ActionHandler<ModelFormAction>) -> Div {
    settings_row_frame(
        MODEL_CONCURRENCY_KEY.to_owned(),
        [section_title(copy::MODEL_FIELD_CONCURRENCY).into_any_element()],
        [stepper(
            MODEL_CONCURRENCY_KEY,
            muted_text(form.cap().to_string()),
            None,
            (
                press_if(
                    form.cap() > theme::MODEL_MIN_CONCURRENCY,
                    action_click(on_action, ModelFormAction::FewerRuns),
                ),
                press(action_click(on_action, ModelFormAction::MoreRuns)),
            ),
        )
        .into_any_element()],
    )
}

pub fn model_provider_dialog(
    form: &ModelForm,
    focus: &FocusHandle,
    on_action: &ActionHandler<ModelFormAction>,
) -> Option<AnyElement> {
    let (title, submit) = form.dialog()?;
    let lane = form.adding().then(|| {
        select_row(
            MODEL_LANE_ID,
            copy::MODEL_FIELD_LANE,
            form.lane().label(),
            SelectState { open: form.lane_menu(), enabled: true },
            ModelFormAction::SetLaneMenu,
            ModelLane::choices(form.openai_keys())
                .into_iter()
                .map(|lane| (lane.label(), ModelFormAction::PickLane(lane)))
                .collect(),
            on_action,
        )
    });
    Some(form_dialog(
        FormDialog {
            selector: MODEL_FORM_ID,
            title,
            body: layout::column(layout::NORMAL).child(
                layout::column(layout::LOOSE)
                    .flex_shrink_0()
                    .when(form.adding(), |body| body.min_h(px(theme::MODEL_KEY_FORM_HEIGHT_PX)))
                    .children(lane)
                    .children(form.fields().iter().map(|field| field_row(form, *field, on_action)))
                    .children(form.help().map(muted_text))
                    .children(form.adding().then(|| concurrency_row(form, on_action))),
            ),
            cancel: button(
                ButtonKind::Secondary,
                MODEL_CANCEL_ID,
                copy::CANCEL,
                press(action_click(on_action, ModelFormAction::Cancel)),
            ),
            submit: button(
                ButtonKind::Primary,
                MODEL_ADD_SUBMIT_ID,
                submit,
                press(action_click(on_action, ModelFormAction::Submit)),
            ),
        },
        focus,
        on_action,
        ModelFormAction::Cancel,
    ))
}

pub fn model_provider_form(form: &ModelForm, on_action: &ActionHandler<ModelFormAction>) -> Div {
    let open = text_action(
        MODEL_ADD_TOGGLE_ID,
        copy::MODEL_ADD_OPEN,
        press(action_click(on_action, ModelFormAction::OpenAdd)),
    );
    layout::column(layout::LOOSE)
        .pb_4()
        .child(label_actions_row(copy::MODEL_ADD_TITLE, [open.into_any_element()]))
        .children(form.removing().map(|label| remove_confirmation(label, on_action)))
}
