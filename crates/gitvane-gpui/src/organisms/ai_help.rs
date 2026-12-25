use gitvane_core::ai_help::AiHelpConsentRecord;
use gpui::prelude::*;
use gpui::{AnyElement, Div, div};
use shared_types::account_registry::AccountProfile;

use crate::atoms::{
    ActionHandler, ButtonKind, action_press, action_press_if, button, edit_action, muted_text,
    text_action, text_input,
};
use crate::copy;
use crate::element_ids::{
    AI_HELP_ACCOUNT_MENU_ID, AI_HELP_ACCOUNTS_LINK_ID, AI_HELP_ADDRESS_ID,
    AI_HELP_ASSIGNMENT_MENU_ID, AI_HELP_EXPLAIN_MODEL_ID, AI_HELP_FIND_ID,
    AI_HELP_MESSAGE_MODEL_ID, AI_HELP_SAVE_ID, AI_HELP_SERVICE_MENU_ID, AI_HELP_SHARED_MODEL_ID,
    AI_HELP_SPLIT_MODEL_ID, AI_HELP_TEST_ID, ai_help_consent_revoke_id,
};
use crate::model::{AiHelpAction, AiHelpForm, AiHelpFormField, AiHelpServiceChoice};
use crate::molecules::{
    SelectState, field_row, muted_row, select_row, settings_group, settings_groups,
};
use crate::organisms::skeleton_rows;

pub struct AiHelpView<'a> {
    pub form: &'a AiHelpForm,
    pub accounts: &'a [AccountProfile],
    pub accounts_loaded: bool,
    pub discovered_models: &'a [String],
    pub finding: bool,
    pub testing: bool,
    pub test_line: Option<&'a str>,
    pub test_failed: bool,
    pub consents: &'a [AiHelpConsentRecord],
    pub consents_loaded: bool,
    pub dirty: bool,
}

fn service_row(form: &AiHelpForm, on_action: &ActionHandler<AiHelpAction>) -> Div {
    select_row(
        AI_HELP_SERVICE_MENU_ID,
        copy::AI_HELP_SERVICE_LABEL,
        form.choice.label(),
        SelectState { open: form.service_menu(), enabled: true },
        AiHelpAction::SetServiceMenu,
        AiHelpServiceChoice::ALL
            .into_iter()
            .map(|choice| (choice.label(), AiHelpAction::SetChoice(choice)))
            .collect(),
        on_action,
    )
}

fn discovered_models_row(
    view: &AiHelpView,
    on_action: &ActionHandler<AiHelpAction>,
) -> Option<Div> {
    (!view.discovered_models.is_empty()).then(|| {
        div().flex().flex_wrap().gap_2().children(view.discovered_models.iter().map(|model| {
            text_action(
                model.clone(),
                model.clone(),
                action_press(on_action, AiHelpAction::PickDiscoveredModel(model.clone())),
            )
        }))
    })
}

fn local_rows(
    form: &AiHelpForm,
    view: &AiHelpView,
    on_action: &ActionHandler<AiHelpAction>,
) -> Div {
    let address = AiHelpFormField::Address;
    let input = text_input(
        AI_HELP_ADDRESS_ID,
        form.text(address),
        address.placeholder(),
        edit_action(on_action, move |text| AiHelpAction::Edit(address, text)),
    )
    .selector(AI_HELP_ADDRESS_ID)
    .on_enter_action(on_action, AiHelpAction::Find);
    let find = button(
        ButtonKind::Secondary,
        AI_HELP_FIND_ID,
        copy::AI_HELP_FIND_BUTTON,
        action_press_if(!view.finding, on_action, AiHelpAction::Find),
    );
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .flex()
                .items_end()
                .gap_2()
                .child(div().flex_1().child(field_row(
                    AI_HELP_ADDRESS_ID.into(),
                    address.label(),
                    input,
                )))
                .child(find),
        )
        .children(discovered_models_row(view, on_action))
}

fn account_row(
    view: &AiHelpView,
    form: &AiHelpForm,
    on_action: &ActionHandler<AiHelpAction>,
) -> Div {
    if !view.accounts_loaded {
        return skeleton_rows(1);
    }
    if view.accounts.is_empty() {
        return div()
            .flex()
            .flex_col()
            .gap_2()
            .child(muted_row(copy::AI_HELP_ACCOUNT_EMPTY))
            .child(text_action(
                AI_HELP_ACCOUNTS_LINK_ID,
                copy::AI_HELP_ACCOUNT_OPEN_PROVIDERS,
                action_press(on_action, AiHelpAction::OpenModelProviders),
            ));
    }
    let selected = form
        .account
        .as_ref()
        .and_then(|id| view.accounts.iter().find(|account| &account.id == id))
        .map(|account| copy::run_account_name(account, None))
        .unwrap_or_else(|| copy::AI_HELP_ACCOUNT_LABEL.to_owned());
    select_row(
        AI_HELP_ACCOUNT_MENU_ID,
        copy::AI_HELP_ACCOUNT_LABEL,
        selected,
        SelectState { open: form.account_menu(), enabled: true },
        AiHelpAction::SetAccountMenu,
        view.accounts
            .iter()
            .map(|account| {
                (
                    copy::run_account_name(account, None),
                    AiHelpAction::SetAccount(account.id.clone()),
                )
            })
            .collect(),
        on_action,
    )
}

fn assignment_row(form: &AiHelpForm, on_action: &ActionHandler<AiHelpAction>) -> Div {
    select_row(
        AI_HELP_ASSIGNMENT_MENU_ID,
        copy::AI_HELP_ASSIGNMENT_LABEL,
        if form.per_function {
            copy::AI_HELP_ASSIGNMENT_PER_FUNCTION
        } else {
            copy::AI_HELP_ASSIGNMENT_SHARED
        },
        SelectState { open: form.assignment_menu(), enabled: true },
        AiHelpAction::SetAssignmentMenu,
        vec![
            (copy::AI_HELP_ASSIGNMENT_SHARED, AiHelpAction::SetPerFunction(false)),
            (copy::AI_HELP_ASSIGNMENT_PER_FUNCTION, AiHelpAction::SetPerFunction(true)),
        ],
        on_action,
    )
}

fn model_field(
    id: &'static str,
    field: AiHelpFormField,
    form: &AiHelpForm,
    on_action: &ActionHandler<AiHelpAction>,
) -> Div {
    let input = text_input(
        id,
        form.text(field),
        field.placeholder(),
        edit_action(on_action, move |text| AiHelpAction::Edit(field, text)),
    )
    .selector(id)
    .on_enter_action(on_action, AiHelpAction::Save);
    field_row(id.into(), field.label(), input)
}

fn model_rows(form: &AiHelpForm, on_action: &ActionHandler<AiHelpAction>) -> Div {
    let row = if form.per_function {
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(model_field(
                AI_HELP_MESSAGE_MODEL_ID,
                AiHelpFormField::MessageModel,
                form,
                on_action,
            ))
            .child(model_field(
                AI_HELP_EXPLAIN_MODEL_ID,
                AiHelpFormField::ExplainModel,
                form,
                on_action,
            ))
            .child(model_field(
                AI_HELP_SPLIT_MODEL_ID,
                AiHelpFormField::SplitModel,
                form,
                on_action,
            ))
    } else {
        model_field(AI_HELP_SHARED_MODEL_ID, AiHelpFormField::SharedModel, form, on_action)
    };
    div().flex().flex_col().gap_3().child(assignment_row(form, on_action)).child(row)
}

fn destination_line(form: &AiHelpForm) -> String {
    match form.choice {
        AiHelpServiceChoice::Off => copy::AI_HELP_DESTINATION_OFF.to_owned(),
        AiHelpServiceChoice::Local => {
            copy::ai_help_destination_local(form.text(AiHelpFormField::Address))
        }
        AiHelpServiceChoice::Account => format!("{}.", copy::AI_HELP_DESTINATION_ACCOUNT_PREFIX),
    }
}

fn save_row(view: &AiHelpView, on_action: &ActionHandler<AiHelpAction>) -> Div {
    div()
        .flex()
        .items_center()
        .gap_3()
        .child(button(
            ButtonKind::Primary,
            AI_HELP_SAVE_ID,
            copy::AI_HELP_SAVE,
            action_press_if(view.dirty, on_action, AiHelpAction::Save),
        ))
        .when(view.dirty, |row| row.child(muted_text(copy::AI_HELP_UNSAVED)))
}

fn test_row(view: &AiHelpView, on_action: &ActionHandler<AiHelpAction>) -> Div {
    let placeholder: &str = match (view.testing, view.test_failed, view.test_line, view.dirty) {
        (true, _, _, _) => copy::JOB_TESTING_AI_HELP,
        (false, true, _, _) => copy::AI_HELP_TEST_FAILED_PLACEHOLDER,
        (false, false, Some(line), _) => line,
        (false, false, None, true) => copy::AI_HELP_TEST_DIRTY,
        (false, false, None, false) => copy::AI_HELP_TEST_IDLE,
    };
    div()
        .flex()
        .items_center()
        .gap_3()
        .child(button(
            ButtonKind::Secondary,
            AI_HELP_TEST_ID,
            copy::AI_HELP_TEST_BUTTON,
            action_press_if(!view.testing && !view.dirty, on_action, AiHelpAction::Test),
        ))
        .child(muted_text(placeholder.to_owned()))
}

fn consent_row(record: &AiHelpConsentRecord, on_action: &ActionHandler<AiHelpAction>) -> Div {
    let revoke_id = ai_help_consent_revoke_id(&record.repository_directory);
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap_3()
        .py_1()
        .child(div().min_w_0().truncate().child(record.repository_directory.clone()))
        .child(text_action(
            revoke_id,
            copy::AI_HELP_CONSENT_REVOKE,
            action_press(on_action, AiHelpAction::BeginRevoke(record.repository_directory.clone())),
        ))
}

fn consent_group(view: &AiHelpView, on_action: &ActionHandler<AiHelpAction>) -> Div {
    let rows: Vec<AnyElement> = if !view.consents_loaded {
        vec![skeleton_rows(1).into_any_element()]
    } else if view.consents.is_empty() {
        vec![muted_row(copy::AI_HELP_CONSENT_EMPTY).into_any_element()]
    } else {
        view.consents
            .iter()
            .map(|record| consent_row(record, on_action).into_any_element())
            .collect()
    };
    settings_group(copy::AI_HELP_CONSENT_GROUP_TITLE, None, None, rows)
}

pub fn ai_help_section(view: &AiHelpView, on_action: &ActionHandler<AiHelpAction>) -> Div {
    let form = view.form;
    let service = div()
        .flex()
        .flex_col()
        .gap_3()
        .child(service_row(form, on_action))
        .when(form.choice == AiHelpServiceChoice::Local, |column| {
            column.child(local_rows(form, view, on_action))
        })
        .when(form.choice == AiHelpServiceChoice::Account, |column| {
            column.child(account_row(view, form, on_action))
        })
        .when(form.choice != AiHelpServiceChoice::Off, |column| {
            column.child(model_rows(form, on_action))
        })
        .child(muted_text(destination_line(form)))
        .child(save_row(view, on_action))
        .child(test_row(view, on_action));
    settings_groups([
        settings_group(copy::AI_HELP_SERVICE_LABEL, None, None, [service.into_any_element()])
            .into_any_element(),
        consent_group(view, on_action).into_any_element(),
    ])
}
