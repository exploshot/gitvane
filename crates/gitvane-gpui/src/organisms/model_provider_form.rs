use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{AnyElement, Div, div};

use crate::atoms::{
    ActionHandler, action_click, edit_action, muted_text, press, press_if, section_title, stepper,
    text_action, text_input,
};
use crate::copy;
use crate::element_ids::{
    MODEL_ADD_SUBMIT_ID, MODEL_ADD_TOGGLE_ID, MODEL_CONCURRENCY_KEY, MODEL_FORM_ID, MODEL_LANE_ID,
    MODEL_REMOVE_CONFIRMATION, MODEL_RENAME_CANCEL_ID, MODEL_RENAME_SAVE_ID, MODEL_TOOL_ID,
    model_field_id,
};
use crate::model::{ModelField, ModelForm, ModelFormAction, ModelLane};
use crate::molecules::{cycle_row, label_actions_row, settings_row_frame};
use crate::organisms::discard_confirmation;
use crate::theme;

fn field_row(
    form: &ModelForm,
    field: ModelField,
    on_action: &ActionHandler<ModelFormAction>,
) -> Div {
    let label = field.label(form.lane());
    let input = text_input(
        model_field_id(label),
        form.text(field),
        field.placeholder(form.lane()),
        edit_action(on_action, move |text| ModelFormAction::Edit(field, text)),
    )
    .autofocus(field != ModelField::Credential)
    .on_enter_action(on_action, ModelFormAction::Submit);
    layout::column(layout::COMPACT).child(section_title(label)).child(input)
}

fn account_form(
    form: &ModelForm,
    (field, submit): (ModelField, &'static str),
    on_action: &ActionHandler<ModelFormAction>,
) -> Div {
    div()
        .debug_selector(|| MODEL_FORM_ID.to_owned())
        .flex()
        .flex_col()
        .gap_3()
        .child(field_row(form, field, on_action))
        .child(
            layout::row(layout::LOOSE)
                .child(text_action(
                    MODEL_RENAME_SAVE_ID,
                    submit,
                    press(action_click(on_action, ModelFormAction::Submit)),
                ))
                .child(text_action(
                    MODEL_RENAME_CANCEL_ID,
                    copy::MODEL_RENAME_CANCEL,
                    press(action_click(on_action, ModelFormAction::Cancel)),
                )),
        )
}

fn remove_confirmation(label: &str, on_action: &ActionHandler<ModelFormAction>) -> Div {
    discard_confirmation(
        MODEL_REMOVE_CONFIRMATION,
        copy::MODEL_REMOVE_TITLE,
        label,
        copy::MODEL_REMOVE_WARNING,
        copy::MODEL_REMOVE_CONFIRM,
        Box::new(action_click(on_action, ModelFormAction::Submit)),
        Box::new(action_click(on_action, ModelFormAction::Cancel)),
    )
}

fn add_form(form: &ModelForm, on_action: &ActionHandler<ModelFormAction>) -> Div {
    let concurrency = settings_row_frame(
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
    );
    let help = match form.lane() {
        ModelLane::ApiKey => copy::MODEL_KEYCHAIN_HELP,
        ModelLane::Local => copy::MODEL_ENDPOINT_HELP,
    };
    div()
        .debug_selector(|| MODEL_FORM_ID.to_owned())
        .flex()
        .flex_col()
        .gap_3()
        .child(cycle_row(
            MODEL_LANE_ID,
            copy::MODEL_FIELD_LANE,
            form.lane_label(),
            action_click(on_action, ModelFormAction::CycleLane),
        ))
        .child(cycle_row(
            MODEL_TOOL_ID,
            copy::MODEL_FIELD_TOOL,
            form.tool_label(),
            action_click(on_action, ModelFormAction::CycleTool),
        ))
        .children(form.fields().iter().map(|field| field_row(form, *field, on_action)))
        .child(muted_text(help))
        .child(concurrency)
        .child(text_action(
            MODEL_ADD_SUBMIT_ID,
            copy::MODEL_ADD_SUBMIT,
            press(action_click(on_action, ModelFormAction::Submit)),
        ))
}

pub fn model_provider_form(form: &ModelForm, on_action: &ActionHandler<ModelFormAction>) -> Div {
    let body: Option<AnyElement> = match (form.account_field(), form.removing()) {
        _ if !form.is_open() => None,
        (_, Some(label)) => Some(remove_confirmation(label, on_action).into_any_element()),
        (Some(field), None) => Some(account_form(form, field, on_action).into_any_element()),
        (None, None) => Some(add_form(form, on_action).into_any_element()),
    };
    let toggle = text_action(
        MODEL_ADD_TOGGLE_ID,
        if form.is_open() && !form.account_scoped() {
            copy::MODEL_ADD_CLOSE
        } else {
            copy::MODEL_ADD_OPEN
        },
        press_if(!form.account_scoped(), action_click(on_action, ModelFormAction::Toggle)),
    );
    layout::column(layout::LOOSE)
        .pb_4()
        .child(label_actions_row(copy::MODEL_ADD_TITLE, [toggle.into_any_element()]))
        .children(body)
}
