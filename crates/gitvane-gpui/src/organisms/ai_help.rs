use gitvane_core::ai_help::{AiHelpConsentRecord, AiHelpConsents, UnreadableAiHelpConsent};
use gpui::prelude::*;
use gpui::{AnyElement, Div, Stateful, div, px};
use shared_types::account_registry::AccountProfile;
use shared_types::ai_help::AiHelpProblem;
use texts::ai_help::consent_scope;

use crate::atoms::{
    ActionHandler, ButtonKind, action_press, action_press_if, button, edit_action, muted_text,
    text_action, text_input, toggle,
};
use crate::copy;
use crate::element_ids::{
    AI_HELP_ACCOUNT_MENU_ID, AI_HELP_ACCOUNTS_LINK_ID, AI_HELP_ADDRESS_ID,
    AI_HELP_ASSIGNMENT_MENU_ID, AI_HELP_EXPLAIN_MODEL_ID, AI_HELP_EXPLAIN_MODEL_MENU_ID,
    AI_HELP_FIND_ID, AI_HELP_MESSAGE_MODEL_ID, AI_HELP_MESSAGE_MODEL_MENU_ID, AI_HELP_SAVE_ID,
    AI_HELP_SERVICE_MENU_ID, AI_HELP_SHARED_MODEL_ID, AI_HELP_SHARED_MODEL_MENU_ID,
    AI_HELP_SPLIT_MODEL_ID, AI_HELP_SPLIT_MODEL_MENU_ID, AI_HELP_TEST_ID,
    AI_HELP_TEST_ROW_SELECTOR, CODE_MEANING_MODEL_MENU_ID, CODE_MEANING_ROW_ID,
    CODE_MEANING_SWITCH_ID, ai_help_consent_revoke_id, ai_help_consent_row_id,
};
use crate::model::{
    AiHelpAccountState, AiHelpAction, AiHelpForm, AiHelpFormField, AiHelpLoad, AiHelpServiceChoice,
};
use crate::molecules::{
    DropdownAlign, RowHeading, SelectState, described_group, explained_input, label_actions_row,
    muted_row, select_control, settings_group, settings_groups, settings_row_frame,
    settings_select_row,
};
use crate::organisms::skeleton_rows;
use crate::theme;

pub struct AiHelpView<'a> {
    pub form: &'a AiHelpForm,
    pub accounts: &'a [AccountProfile],
    pub load: AiHelpLoad,
    pub problem: Option<AiHelpProblem>,
    pub discovered_models: &'a [String],
    pub finding: bool,
    pub testing: bool,
    pub test_line: Option<&'a str>,
    pub test_failed: bool,
    pub consents: Option<&'a AiHelpConsents>,
    pub meaning: Option<&'a str>,
    pub meaning_busy: bool,
    pub meaning_models: &'a [String],
    pub meaning_menu: bool,
    pub dirty: bool,
}

fn meaning_row(view: &AiHelpView, on_action: &ActionHandler<AiHelpAction>) -> Div {
    let on = view.meaning.is_some();
    let enabled = !view.meaning_busy && view.load == AiHelpLoad::Loaded;
    let click =
        enabled.then(|| action_press(on_action, AiHelpAction::SwitchCodeMeaning(!on))).flatten();
    let state = match view.meaning {
        _ if view.meaning_busy => copy::CODE_MEANING_CHECKING.to_owned(),
        Some(model) => copy::code_meaning_on(model),
        None => copy::AI_HELP_CHOICE_OFF.to_owned(),
    };
    let control = toggle(CODE_MEANING_SWITCH_ID, on, click);
    let picker = select_control(
        CODE_MEANING_MODEL_MENU_ID,
        view.meaning.map_or(copy::AI_HELP_MODEL_PICK.to_owned(), str::to_owned),
        SelectState { open: view.meaning_menu, enabled },
        AiHelpAction::SetMeaningMenu,
        view.meaning_models
            .iter()
            .map(|model| (model.clone(), AiHelpAction::PickMeaningModel(model.clone())))
            .collect(),
        DropdownAlign::End,
        on_action,
    )
    .w(px(theme::SETTINGS_CONTROL_WIDTH_PX));
    label_actions_row(
        CODE_MEANING_ROW_ID.into(),
        copy::CODE_MEANING_LABEL,
        &copy::ABOUT_CODE_MEANING,
        [
            muted_text(state).into_any_element(),
            picker.into_any_element(),
            control.into_any_element(),
        ],
    )
}

fn service_row(view: &AiHelpView, on_action: &ActionHandler<AiHelpAction>) -> Div {
    let form = view.form;
    let loading = view.load == AiHelpLoad::Loading;
    let status = match () {
        _ if loading => String::new(),
        _ if form.saved_changed => copy::AI_HELP_SAVED_CHANGED.to_owned(),
        _ => destination_line(view),
    };
    settings_select_row(
        AI_HELP_SERVICE_MENU_ID,
        RowHeading::new(copy::AI_HELP_SERVICE_LABEL, &copy::ABOUT_AI_SERVICE),
        (
            if loading { copy::JOB_LOADING_AI_HELP } else { form.choice.label() }.into(),
            SelectState { open: form.service_menu, enabled: !loading },
            AiHelpServiceChoice::ALL
                .into_iter()
                .map(|choice| (choice.label().into(), AiHelpAction::SetChoice(choice)))
                .collect(),
        ),
        AiHelpAction::SetServiceMenu,
        [muted_text(status).h_5().truncate().into_any_element()],
        on_action,
    )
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
    .on_enter_action(on_action, AiHelpAction::CheckAddress);
    let find = button(
        ButtonKind::Secondary,
        AI_HELP_FIND_ID,
        copy::AI_HELP_FIND_BUTTON,
        action_press_if(!view.finding, on_action, AiHelpAction::Find),
    );
    div().flex().flex_col().gap_2().child(
        div()
            .flex()
            .items_end()
            .gap_2()
            .child(div().flex_1().child(explained_input(
                AI_HELP_ADDRESS_ID,
                address.label(),
                copy::ai_help_field_about(address),
                input,
            )))
            .child(find),
    )
}

fn account_row(
    view: &AiHelpView,
    form: &AiHelpForm,
    on_action: &ActionHandler<AiHelpAction>,
) -> Div {
    let selected = match form.account_state(view.accounts) {
        AiHelpAccountState::Unchosen => copy::AI_HELP_ACCOUNT_UNCHOSEN.to_owned(),
        AiHelpAccountState::Unavailable => copy::AI_HELP_ACCOUNT_UNAVAILABLE.to_owned(),
        AiHelpAccountState::Available(account) => copy::run_account_name(account, None),
    };
    let providers = text_action(
        AI_HELP_ACCOUNTS_LINK_ID,
        copy::AI_HELP_ACCOUNT_OPEN_PROVIDERS,
        action_press(on_action, AiHelpAction::OpenModelProviders),
    );
    settings_select_row(
        AI_HELP_ACCOUNT_MENU_ID,
        RowHeading::new(copy::AI_HELP_ACCOUNT_LABEL, &copy::ABOUT_AI_ACCOUNT),
        (
            selected.into(),
            SelectState { open: form.account_menu, enabled: !view.accounts.is_empty() },
            view.accounts
                .iter()
                .map(|account| {
                    (
                        copy::run_account_name(account, None).into(),
                        AiHelpAction::SetAccount(account.id.clone()),
                    )
                })
                .collect(),
        ),
        AiHelpAction::SetAccountMenu,
        [providers.into_any_element()],
        on_action,
    )
}

fn assignment_row(form: &AiHelpForm, on_action: &ActionHandler<AiHelpAction>) -> Div {
    let value = if form.per_function {
        copy::AI_HELP_ASSIGNMENT_PER_FUNCTION
    } else {
        copy::AI_HELP_ASSIGNMENT_SHARED
    };
    settings_select_row(
        AI_HELP_ASSIGNMENT_MENU_ID,
        RowHeading::new(copy::AI_HELP_ASSIGNMENT_LABEL, &copy::ABOUT_AI_ASSIGNMENT),
        (
            value.into(),
            SelectState { open: form.assignment_menu, enabled: true },
            vec![
                (copy::AI_HELP_ASSIGNMENT_SHARED.into(), AiHelpAction::SetPerFunction(false)),
                (copy::AI_HELP_ASSIGNMENT_PER_FUNCTION.into(), AiHelpAction::SetPerFunction(true)),
            ],
        ),
        AiHelpAction::SetAssignmentMenu,
        [],
        on_action,
    )
}

fn model_field(
    id: &'static str,
    field: AiHelpFormField,
    view: &AiHelpView,
    on_action: &ActionHandler<AiHelpAction>,
) -> Div {
    let form = view.form;
    let input = text_input(
        id,
        form.text(field),
        field.placeholder(),
        edit_action(on_action, move |text| AiHelpAction::Edit(field, text)),
    )
    .selector(id)
    .on_enter_action(on_action, AiHelpAction::Save);
    if form.choice != AiHelpServiceChoice::Local {
        return explained_input(id, field.label(), copy::ai_help_field_about(field), input);
    }
    let menu_id = match field {
        AiHelpFormField::SharedModel => AI_HELP_SHARED_MODEL_MENU_ID,
        AiHelpFormField::MessageModel => AI_HELP_MESSAGE_MODEL_MENU_ID,
        AiHelpFormField::ExplainModel => AI_HELP_EXPLAIN_MODEL_MENU_ID,
        AiHelpFormField::SplitModel => AI_HELP_SPLIT_MODEL_MENU_ID,
        AiHelpFormField::Address => {
            return explained_input(id, field.label(), copy::ai_help_field_about(field), input);
        }
    };
    let menu = select_control(
        menu_id,
        copy::AI_HELP_MODEL_PICK,
        SelectState {
            open: form.model_menu == Some(field),
            enabled: !view.discovered_models.is_empty(),
        },
        move |open| AiHelpAction::SetModelMenu(open.then_some(field)),
        view.discovered_models
            .iter()
            .map(|model| (model.clone(), AiHelpAction::PickDiscoveredModel(field, model.clone())))
            .collect(),
        DropdownAlign::Start,
        on_action,
    );
    div()
        .flex()
        .items_end()
        .gap_2()
        .child(div().flex_1().min_w_0().child(explained_input(
            id,
            field.label(),
            copy::ai_help_field_about(field),
            input,
        )))
        .child(menu)
}

fn model_rows(view: &AiHelpView, on_action: &ActionHandler<AiHelpAction>) -> Div {
    let form = view.form;
    let row = if form.per_function {
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(model_field(
                AI_HELP_MESSAGE_MODEL_ID,
                AiHelpFormField::MessageModel,
                view,
                on_action,
            ))
            .child(model_field(
                AI_HELP_EXPLAIN_MODEL_ID,
                AiHelpFormField::ExplainModel,
                view,
                on_action,
            ))
            .child(model_field(
                AI_HELP_SPLIT_MODEL_ID,
                AiHelpFormField::SplitModel,
                view,
                on_action,
            ))
    } else {
        model_field(AI_HELP_SHARED_MODEL_ID, AiHelpFormField::SharedModel, view, on_action)
    };
    div().flex().flex_col().gap_3().child(assignment_row(form, on_action)).child(row)
}

fn destination_line(view: &AiHelpView) -> String {
    let form = view.form;
    if view.load == AiHelpLoad::Failed {
        return copy::AI_HELP_LOAD_FAILED_LINE.to_owned();
    }
    if !view.dirty
        && let Some(problem) = view.problem
    {
        return copy::ai_help_problem(problem).to_owned();
    }
    match form.choice {
        AiHelpServiceChoice::Off if view.dirty => copy::AI_HELP_DESTINATION_OFF_UNSAVED.to_owned(),
        AiHelpServiceChoice::Off => copy::AI_HELP_DESTINATION_OFF.to_owned(),
        AiHelpServiceChoice::Local => {
            match gitvane_core::ai_help::validate_ai_help_local_address(form.address.trim()) {
                Ok(()) => copy::ai_help_destination_local(form.address.trim()),
                Err(_) => copy::AI_HELP_DESTINATION_INVALID.to_owned(),
            }
        }
        AiHelpServiceChoice::Account => match form.account_state(view.accounts) {
            AiHelpAccountState::Unchosen => copy::AI_HELP_ACCOUNT_UNCHOSEN.to_owned(),
            AiHelpAccountState::Unavailable => copy::AI_HELP_ACCOUNT_UNAVAILABLE.to_owned(),
            AiHelpAccountState::Available(account) => {
                match account.credential.service_url(account.tool) {
                    Some(address) => copy::ai_help_destination_account(address),
                    None => copy::AI_HELP_ACCOUNT_UNAVAILABLE.to_owned(),
                }
            }
        },
    }
}

pub fn ai_help_save_row(view: &AiHelpView, on_action: &ActionHandler<AiHelpAction>) -> Option<Div> {
    let row = div().flex().items_center().gap_3().child(button(
        ButtonKind::Primary,
        AI_HELP_SAVE_ID,
        copy::AI_HELP_SAVE,
        action_press_if(
            view.dirty && view.form.submit_with_accounts(view.accounts).is_ok(),
            on_action,
            AiHelpAction::Save,
        ),
    ));
    (view.load != AiHelpLoad::Loading).then_some(row)
}

fn test_row(view: &AiHelpView, on_action: &ActionHandler<AiHelpAction>) -> Div {
    let placeholder: &str = match (view.testing, view.test_failed, view.test_line, view.dirty) {
        (true, _, _, _) => copy::JOB_TESTING_AI_HELP.as_str(),
        (false, true, _, _) => copy::AI_HELP_TEST_FAILED_PLACEHOLDER.as_str(),
        (false, false, Some(line), _) => line,
        (false, false, None, true) => copy::AI_HELP_TEST_DIRTY.as_str(),
        (false, false, None, false) => copy::AI_HELP_TEST_IDLE.as_str(),
    };
    let test = button(
        ButtonKind::Secondary,
        AI_HELP_TEST_ID,
        copy::AI_HELP_TEST_BUTTON,
        action_press_if(!view.testing && !view.dirty, on_action, AiHelpAction::Test),
    );
    settings_row_frame(
        AI_HELP_TEST_ROW_SELECTOR.to_owned(),
        RowHeading::new(copy::AI_HELP_TEST_LABEL, &copy::ABOUT_ROW_AI_TEST),
        [muted_text(placeholder.to_owned()).into_any_element()],
        [test.into_any_element()],
    )
}

fn consent_service(record: &AiHelpConsentRecord) -> String {
    copy::ai_help_consent_service(&record.address, &record.model, record.account_label.as_deref())
}

fn revoke_action(
    id: &str,
    subject: String,
    label: String,
    on_action: &ActionHandler<AiHelpAction>,
) -> Stateful<Div> {
    text_action(
        ai_help_consent_revoke_id(id),
        copy::AI_HELP_REVOKE_CONFIRM.as_str(),
        action_press(on_action, AiHelpAction::BeginRevoke { id: id.to_owned(), subject }),
    )
    .aria_label(label)
}

pub fn ai_help_consent_revoke(
    record: &AiHelpConsentRecord,
    on_action: &ActionHandler<AiHelpAction>,
) -> Stateful<Div> {
    let service = format!("{} ({})", consent_service(record), consent_scope(record.scope));
    revoke_action(
        &record.id,
        copy::ai_help_consent_subject(&record.repository_directory, &service),
        copy::ai_help_consent_action(&record.repository_directory, &service),
        on_action,
    )
}

fn consent_row(
    id: &str,
    directory: String,
    details: impl IntoIterator<Item = String>,
    answer: Option<&'static str>,
    revoke: Stateful<Div>,
) -> AnyElement {
    let name = div().min_w_0().truncate().child(directory.clone()).into_any_element();
    let heading = RowHeading {
        name: Some(name),
        ..RowHeading::new(directory, &copy::ABOUT_GROUP_AI_CHOICES)
    };
    let details =
        details.into_iter().map(|detail| muted_text(detail).truncate().into_any_element());
    let controls = answer.map(|answer| muted_text(answer).into_any_element());
    let controls = controls.into_iter().chain([revoke.into_any_element()]);
    let selector = ai_help_consent_row_id(id).to_string();
    settings_row_frame(selector, heading, details, controls).into_any_element()
}

fn readable_consent_row(
    record: &AiHelpConsentRecord,
    on_action: &ActionHandler<AiHelpAction>,
) -> AnyElement {
    let unused = copy::ai_help_consent_unused(record.made_for);
    let answer =
        if record.granted { copy::AI_HELP_CONSENT_ALLOWED } else { copy::AI_HELP_CONSENT_DECLINED };
    consent_row(
        &record.id,
        record.repository_directory.clone(),
        [consent_service(record), consent_scope(record.scope).to_owned()]
            .into_iter()
            .chain(unused.map(str::to_owned)),
        unused.is_none().then_some(answer.as_str()),
        ai_help_consent_revoke(record, on_action),
    )
}

fn unreadable_consent_row(
    record: &UnreadableAiHelpConsent,
    on_action: &ActionHandler<AiHelpAction>,
) -> AnyElement {
    let directory = copy::ai_help_consent_folder(record.repository_directory.as_deref());
    let revoke = revoke_action(
        &record.id,
        directory.clone(),
        copy::ai_help_unreadable_consent_action(&directory),
        on_action,
    );
    let note = copy::AI_HELP_CONSENT_UNREADABLE.to_owned();
    consent_row(&record.id, directory, [note], None, revoke)
}

fn consent_group(view: &AiHelpView, on_action: &ActionHandler<AiHelpAction>) -> Div {
    let rows: Vec<AnyElement> = match view.consents {
        None => vec![muted_row(copy::AI_HELP_CONSENT_UNREAD).into_any_element()],
        Some(AiHelpConsents { readable, unreadable })
            if readable.is_empty() && unreadable.is_empty() =>
        {
            vec![muted_row(copy::AI_HELP_CONSENT_EMPTY).into_any_element()]
        }
        Some(AiHelpConsents { readable, unreadable }) => readable
            .iter()
            .map(|record| readable_consent_row(record, on_action))
            .chain(unreadable.iter().map(|record| unreadable_consent_row(record, on_action)))
            .collect(),
    };
    described_group(copy::AI_HELP_CONSENT_GROUP_TITLE, &copy::ABOUT_GROUP_AI_CHOICES, None, rows)
}

pub fn ai_help_section(view: &AiHelpView, on_action: &ActionHandler<AiHelpAction>) -> Div {
    let form = view.form;
    if view.load == AiHelpLoad::Loading {
        let loading = div()
            .flex()
            .flex_col()
            .gap_3()
            .min_h(px(theme::AI_HELP_LOADING_HEIGHT_PX))
            .child(service_row(view, on_action))
            .child(skeleton_rows(theme::AI_HELP_LOADING_ROWS));
        return settings_groups([settings_group(
            copy::AI_HELP_SERVICE_LABEL,
            None,
            [loading.into_any_element()],
        )
        .into_any_element()]);
    }
    let service = div()
        .flex()
        .flex_col()
        .gap_3()
        .child(service_row(view, on_action))
        .when(form.choice == AiHelpServiceChoice::Local, |column| {
            column.child(local_rows(form, view, on_action))
        })
        .when(form.choice == AiHelpServiceChoice::Account, |column| {
            column.child(account_row(view, form, on_action))
        })
        .when(form.choice != AiHelpServiceChoice::Off, |column| {
            column.child(model_rows(view, on_action))
        })
        .child(test_row(view, on_action));
    settings_groups([
        settings_group(copy::AI_HELP_SERVICE_LABEL, None, [service.into_any_element()])
            .into_any_element(),
        settings_group(
            copy::CODE_MEANING_GROUP,
            None,
            [meaning_row(view, on_action).into_any_element()],
        )
        .into_any_element(),
        consent_group(view, on_action).into_any_element(),
    ])
}
