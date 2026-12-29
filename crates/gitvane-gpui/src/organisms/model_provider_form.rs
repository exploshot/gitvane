use gitvane_core::antigravity::{ANTIGRAVITY_TERMS_NOTE, ANTIGRAVITY_TERMS_URL};
use gpui::prelude::*;
use gpui::{AnyElement, Div, FocusHandle, div, px};

use super::modal_overlay::{FormDialog, form_dialog};
use crate::atoms::{
    ActionHandler, ButtonKind, action_click, button, edit_action, muted_text, press, press_if,
    stepper, text_input,
};
use crate::copy;
use crate::element_ids::{
    MODEL_ADD_SUBMIT_ID, MODEL_CANCEL_ID, MODEL_CONCURRENCY_KEY, MODEL_FORM_ID, MODEL_LANE_ID,
    MODEL_REMOVE_CONFIRMATION, MODEL_TERMS_CONFIRMATION, model_field_id,
};
use crate::model::{ManagementConfirmation, ModelField, ModelForm, ModelFormAction, ModelLane};
use crate::molecules::content_layout as layout;
use crate::molecules::{
    RowHeading, SelectState, explained_input, explained_select_row, settings_row_frame,
};
use crate::organisms::scrim_modal;
use crate::organisms::{agreement_card, discard_confirmation};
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
    let about = copy::model_field_about(field);
    let key = model_field_id(label);
    if field == ModelField::Key {
        let secret = crate::molecules::secret_input(id, form.text(field), input);
        explained_input(&key, label, about, secret)
    } else {
        explained_input(&key, label, about, input)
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

fn antigravity_terms(on_action: &ActionHandler<ModelFormAction>) -> AnyElement {
    let text = ManagementConfirmation {
        title: copy::MODEL_ANTIGRAVITY_TERMS_TITLE,
        warning: ANTIGRAVITY_TERMS_NOTE,
        confirm: copy::MODEL_ANTIGRAVITY_TERMS_CONFIRM,
        subject: ANTIGRAVITY_TERMS_URL.to_owned(),
    };
    scrim_modal(agreement_card(
        MODEL_TERMS_CONFIRMATION,
        &text,
        Box::new(action_click(on_action, ModelFormAction::Submit)),
        Box::new(action_click(on_action, ModelFormAction::Cancel)),
    ))
}

fn concurrency_row(form: &ModelForm, on_action: &ActionHandler<ModelFormAction>) -> Div {
    settings_row_frame(
        MODEL_CONCURRENCY_KEY.to_owned(),
        RowHeading::new(copy::MODEL_FIELD_CONCURRENCY, &copy::ABOUT_MODEL_CONCURRENCY),
        [],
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
        explained_select_row(
            MODEL_LANE_ID,
            RowHeading::new(copy::MODEL_FIELD_LANE, form.lane().about()),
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
    div()
        .children(form.removing().map(|label| remove_confirmation(label, on_action)))
        .children(form.asks_antigravity_terms().then(|| antigravity_terms(on_action)))
}
