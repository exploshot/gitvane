use gitvane_gpui::model::{
    AiHelpForm, AiHelpFormField, AiHelpFormRefusal, AiHelpServiceChoice, ManagedCommand,
};
use shared_types::account_registry::AccountId;
use shared_types::ai_help::{AiHelpModelAssignment, AiHelpService, AiHelpSettings};

const ACCOUNT_ID: &str = "12345678-1234-4234-8234-123456789abc";

fn account(id: &str) -> AccountId {
    AccountId::try_from(id.to_owned()).expect("valid account id")
}

fn shared(service: AiHelpService, model: &str) -> AiHelpSettings {
    AiHelpSettings { service, models: AiHelpModelAssignment::Shared { model: model.to_owned() } }
}

fn submitted(form: &AiHelpForm) -> AiHelpSettings {
    match form.submit() {
        Ok(ManagedCommand::SetAiHelpSettings(settings)) => settings,
        other => panic!("expected SetAiHelpSettings, got {other:?}"),
    }
}

#[test]
fn off_round_trips_through_from_settings_and_submit() {
    let settings = shared(AiHelpService::Off, "");
    let form = AiHelpForm::from_settings(&settings);
    assert_eq!(form.choice, AiHelpServiceChoice::Off);
    assert!(form.matches_settings(&settings));
    assert_eq!(submitted(&form), settings);
}

#[test]
fn local_round_trips_with_shared_model() {
    let settings =
        shared(AiHelpService::Local { address: "http://localhost:11434/v1".to_owned() }, "llama3");
    let form = AiHelpForm::from_settings(&settings);
    assert_eq!(form.choice, AiHelpServiceChoice::Local);
    assert_eq!(form.address, "http://localhost:11434/v1");
    assert!(form.matches_settings(&settings));
    assert_eq!(submitted(&form), settings);
}

#[test]
fn account_round_trips_with_per_function_models() {
    let settings = AiHelpSettings {
        service: AiHelpService::Account { account: account(ACCOUNT_ID) },
        models: AiHelpModelAssignment::PerFunction {
            message: "gpt-message".to_owned(),
            explain: "gpt-explain".to_owned(),
            split: "gpt-split".to_owned(),
        },
    };
    let form = AiHelpForm::from_settings(&settings);
    assert_eq!(form.choice, AiHelpServiceChoice::Account);
    assert_eq!(form.account, Some(account(ACCOUNT_ID)));
    assert!(form.per_function);
    assert!(form.matches_settings(&settings));
    assert_eq!(submitted(&form), settings);
}

#[test]
fn local_without_an_address_is_refused() {
    let mut form = AiHelpForm::default();
    form.set_choice(AiHelpServiceChoice::Local);
    assert_eq!(form.submit(), Err(AiHelpFormRefusal::AddressRequired));
}

#[test]
fn account_without_a_choice_is_refused() {
    let mut form = AiHelpForm::default();
    form.set_choice(AiHelpServiceChoice::Account);
    assert_eq!(form.submit(), Err(AiHelpFormRefusal::AccountRequired));
}

#[test]
fn local_without_a_model_is_refused() {
    let mut form = AiHelpForm::default();
    form.set_choice(AiHelpServiceChoice::Local);
    form.set_text(AiHelpFormField::Address, "http://localhost:11434/v1".to_owned());
    assert_eq!(form.submit(), Err(AiHelpFormRefusal::ModelRequired(AiHelpFormField::SharedModel)));
}

#[test]
fn per_function_requires_every_field() {
    let mut form = AiHelpForm::default();
    form.set_choice(AiHelpServiceChoice::Local);
    form.set_text(AiHelpFormField::Address, "http://localhost:11434/v1".to_owned());
    form.set_per_function(true);
    form.set_text(AiHelpFormField::MessageModel, "llama3".to_owned());
    assert_eq!(form.submit(), Err(AiHelpFormRefusal::ModelRequired(AiHelpFormField::ExplainModel)));
    form.set_text(AiHelpFormField::ExplainModel, "llama3".to_owned());
    assert_eq!(form.submit(), Err(AiHelpFormRefusal::ModelRequired(AiHelpFormField::SplitModel)));
    form.set_text(AiHelpFormField::SplitModel, "llama3".to_owned());
    assert!(form.submit().is_ok());
}

#[test]
fn off_needs_no_model_even_when_fields_are_empty() {
    let form = AiHelpForm::default();
    assert_eq!(form.choice, AiHelpServiceChoice::Off);
    assert!(form.submit().is_ok());
}

#[test]
fn setting_choice_account_or_per_function_closes_their_own_menu() {
    let mut form = AiHelpForm::default();
    form.set_service_menu(true);
    form.set_choice(AiHelpServiceChoice::Account);
    assert!(!form.service_menu());

    form.set_account_menu(true);
    form.set_account(account(ACCOUNT_ID));
    assert!(!form.account_menu());

    form.set_assignment_menu(true);
    form.set_per_function(true);
    assert!(!form.assignment_menu());
}

#[test]
fn applying_local_discovery_switches_choice_and_fills_the_address() {
    let mut form = AiHelpForm::default();
    form.set_choice(AiHelpServiceChoice::Account);
    form.apply_local_discovery("http://localhost:1234/v1".to_owned());
    assert_eq!(form.choice, AiHelpServiceChoice::Local);
    assert_eq!(form.address, "http://localhost:1234/v1");
}

#[test]
fn applying_a_discovered_model_fills_every_model_field() {
    let mut form = AiHelpForm::default();
    form.set_per_function(true);
    form.apply_discovered_model("llama3".to_owned());
    assert_eq!(form.text(AiHelpFormField::SharedModel), "llama3");
    assert_eq!(form.text(AiHelpFormField::MessageModel), "llama3");
    assert_eq!(form.text(AiHelpFormField::ExplainModel), "llama3");
    assert_eq!(form.text(AiHelpFormField::SplitModel), "llama3");
}

#[test]
fn fields_switch_between_shared_and_per_function() {
    let mut form = AiHelpForm::default();
    assert_eq!(form.fields(), &[AiHelpFormField::Address, AiHelpFormField::SharedModel]);
    form.set_per_function(true);
    assert_eq!(
        form.fields(),
        &[
            AiHelpFormField::Address,
            AiHelpFormField::MessageModel,
            AiHelpFormField::ExplainModel,
            AiHelpFormField::SplitModel,
        ]
    );
}

#[test]
fn matches_settings_is_false_after_an_edit() {
    let settings = shared(AiHelpService::Off, "");
    let mut form = AiHelpForm::from_settings(&settings);
    form.set_choice(AiHelpServiceChoice::Local);
    form.set_text(AiHelpFormField::Address, "http://localhost:11434/v1".to_owned());
    form.set_text(AiHelpFormField::SharedModel, "llama3".to_owned());
    assert!(!form.matches_settings(&settings));
}
