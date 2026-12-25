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
fn discovery_only_applies_to_the_local_address_that_started_it() {
    let mut form = AiHelpForm::default();
    form.set_choice(AiHelpServiceChoice::Local);
    let address = form.address.trim().to_owned();
    assert!(form.apply_local_discovery(&address, "http://localhost:1234/v1".to_owned()));
    assert_eq!(form.address, "http://localhost:1234/v1");
    let address = form.address.trim().to_owned();
    form.set_text(AiHelpFormField::Address, "http://localhost:8080/v1".to_owned());
    assert!(!form.apply_local_discovery(&address, "http://localhost:11434/v1".to_owned()));
    assert_eq!(form.address, "http://localhost:8080/v1");
    let address = form.address.trim().to_owned();
    form.set_choice(AiHelpServiceChoice::Account);
    assert!(!form.apply_local_discovery(&address, "http://localhost:11434/v1".to_owned()));
    assert_eq!(form.choice, AiHelpServiceChoice::Account);
}

#[test]
fn test_results_depend_on_the_service_and_models_used() {
    let settings =
        shared(AiHelpService::Local { address: "http://localhost:8080/v1".to_owned() }, "model");
    let mut form = AiHelpForm::from_settings(&settings);
    assert!(form.accept_test(&settings, Some("Local answer".to_owned()), false));
    form.set_text(AiHelpFormField::MessageModel, "unused model".to_owned());
    form.set_account(account(ACCOUNT_ID));
    form.set_choice(AiHelpServiceChoice::Local);
    form.set_text(AiHelpFormField::SharedModel, " model ".to_owned());
    assert_eq!(form.test_line.as_deref(), Some("Local answer"));
    assert!(form.accept_test(&settings, Some("Later local answer".to_owned()), false));
    form.set_text(AiHelpFormField::SharedModel, "different model".to_owned());
    assert_eq!(form.test_line, None);
    assert!(!form.accept_test(&settings, Some("Late answer".to_owned()), false));
    assert!(!form.accept_test(&settings, None, true));
    assert!(!form.test_failed);
    form.set_choice(AiHelpServiceChoice::Account);
    assert!(!form.accept_test(&settings, Some("Late local answer".to_owned()), false));
    let settings = submitted(&form);
    assert!(form.accept_test(&settings, Some("Account answer".to_owned()), false));
    form.set_text(AiHelpFormField::Address, "http://localhost:1234/v1".to_owned());
    assert_eq!(form.test_line.as_deref(), Some("Account answer"));
    form.set_choice(AiHelpServiceChoice::Off);
    assert_eq!(form.test_line, None);
    assert!(!form.accept_test(&settings, Some("Late account answer".to_owned()), false));
}

#[test]
fn discovery_survives_model_edits_and_rejects_another_address() {
    use gitvane_core::ai_help::{LocalAiHelpProblem, LocalAiHelpSearch, LocalAiHelpService};
    use gitvane_gpui::model::AiHelpDiscovery;
    let mut form = AiHelpForm::default();
    form.set_choice(AiHelpServiceChoice::Local);
    let address = form.address.trim().to_owned();
    form.set_text(AiHelpFormField::SharedModel, "typed while finding".to_owned());
    let found = LocalAiHelpService {
        address: "http://localhost:8080/v1".to_owned(),
        models: vec!["discovered model".to_owned()],
    };
    let problems = vec![LocalAiHelpProblem {
        address: "http://localhost:11434/v1".to_owned(),
        reason: "the service asks for a key".to_owned(),
    }];
    let search =
        LocalAiHelpSearch { service: Some(found), silent: Vec::new(), problems: problems.clone() };
    assert_eq!(
        form.complete_discovery(&address, false, Ok(search)).expect("discovery"),
        AiHelpDiscovery::Found { models: vec!["discovered model".to_owned()], problems }
    );
    assert_eq!(form.text(AiHelpFormField::SharedModel), "typed while finding");
    assert_eq!(form.address, "http://localhost:8080/v1");
    assert_eq!(
        form.complete_discovery(&address, false, Ok(LocalAiHelpSearch::default()))
            .expect("stale discovery"),
        AiHelpDiscovery::Ignored
    );
}

#[test]
fn unchanged_reload_preserves_test_results_and_open_menus() {
    let settings =
        shared(AiHelpService::Local { address: "http://localhost:8080/v1".to_owned() }, "model");
    let mut form = AiHelpForm::from_settings(&settings);
    for failed in [false, true] {
        assert!(form.accept_test(&settings, Some("Test result".to_owned()), failed));
        form.set_service_menu(true);
        form.set_account_menu(true);
        form.set_assignment_menu(true);
        form.set_model_menu(Some(AiHelpFormField::SharedModel));
        let before = form.clone();
        form.reload(&settings, &settings);
        assert_eq!(form, before);
    }
}

#[test]
fn reload_preserves_unsaved_input_and_accepts_changes_when_clean() {
    let saved =
        shared(AiHelpService::Local { address: "http://localhost:8080/v1".to_owned() }, "saved");
    let next = shared(saved.service.clone(), "other window");
    let mut form = AiHelpForm::from_settings(&saved);
    form.set_text(AiHelpFormField::SharedModel, "unsaved".to_owned());
    form.reload(&saved, &saved);
    assert_eq!(form.text(AiHelpFormField::SharedModel), "unsaved");
    form.reload(&saved, &next);
    assert_eq!(form.text(AiHelpFormField::SharedModel), "unsaved");
    assert!(form.saved_changed);
    form.reload(&next, &next);
    assert!(form.saved_changed);
    assert_eq!(submitted(&form).models, shared(saved.service.clone(), "unsaved").models);
    form.mark_saved();
    assert!(!form.saved_changed);
    let mut clean = AiHelpForm::from_settings(&saved);
    clean.reload(&saved, &next);
    assert_eq!(submitted(&clean), next);
}

#[test]
fn missing_saved_account_has_a_distinct_state_and_blocks_save() {
    use gitvane_gpui::model::AiHelpAccountState;
    let mut form = AiHelpForm::default();
    form.set_choice(AiHelpServiceChoice::Account);
    assert_eq!(form.account_state(&[]), AiHelpAccountState::Unchosen);
    form.set_account(account(ACCOUNT_ID));
    assert_eq!(form.account_state(&[]), AiHelpAccountState::Unavailable);
    assert_eq!(form.submit_with_accounts(&[]), Err(AiHelpFormRefusal::AccountUnavailable));
}

#[test]
fn cancelled_ai_search_does_not_produce_a_missing_service_report() {
    use gitvane_core::ai_help::LocalAiHelpSearch;
    use gitvane_gpui::jobs::{JobOutcome, failure_outcome};
    use gitvane_gpui::model::AiHelpDiscovery;
    use shared_errors::{AiHelpRefusal, Error};
    let mut form = AiHelpForm::default();
    form.set_choice(AiHelpServiceChoice::Local);
    let error = Error::AiHelp { reason: AiHelpRefusal::Cancelled };
    assert_eq!(failure_outcome(&error), JobOutcome::Cancelled);
    assert_eq!(
        form.complete_discovery("", false, Err(error)).expect("cancelled search"),
        AiHelpDiscovery::Ignored
    );
    assert_eq!(
        form.complete_discovery("", true, Ok(LocalAiHelpSearch::default()))
            .expect("cancelled empty result"),
        AiHelpDiscovery::Ignored
    );
    let silent = vec!["http://localhost:1234/v1".to_owned()];
    let search = LocalAiHelpSearch { silent: silent.clone(), ..LocalAiHelpSearch::default() };
    assert_eq!(
        form.complete_discovery("", false, Ok(search)).expect("completed search"),
        AiHelpDiscovery::NotFound { silent, problems: Vec::new() }
    );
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
