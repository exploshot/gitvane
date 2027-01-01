use shared_types::CodeMeaningChoice;
use shared_types::account_registry::{AccountCredentialReference, AccountId, AccountToolKind};
use shared_types::ai_help::{AiHelpModelAssignment, AiHelpService, AiHelpSettings};

use crate::common;

const ACCOUNT_ID: &str = "12345678-1234-4234-8234-123456789abc";
pub const ADDRESS: &str = "https://api.example.test/v1";
pub const MODEL: &str = "cheap-model";

pub fn save_account_service(store: &store::SqlStore) {
    let id = AccountId::try_from(ACCOUNT_ID.to_owned()).expect("account id");
    let (_, revision) = store.load_configured_account_registry_revision().expect("registry");
    store
        .mutate_configured_account_registry(
            revision,
            store::AccountRegistryMutation::Add(crate::record_seed::enabled_account(
                id.clone(),
                AccountToolKind::Codex,
                "AI help account".to_owned(),
                AccountCredentialReference::OpenAiCompatible {
                    handle: format!("keychain:{ACCOUNT_ID}"),
                    url: ADDRESS.to_owned(),
                    model: MODEL.to_owned(),
                },
            )),
        )
        .expect("add account");
    let settings = AiHelpSettings {
        service: AiHelpService::Account { account: id },
        models: AiHelpModelAssignment::Shared { model: MODEL.to_owned() },
    };
    store::set_ai_help_settings(store, &settings).expect("settings");
}

#[test]
fn consent_names_the_root_and_the_model_and_an_unreadable_choice_can_be_forgotten() {
    let fixture = common::repository();
    let root = fixture.path.to_str().expect("root");
    let subfolder = fixture.path.join("sub");
    std::fs::create_dir(&subfolder).expect("subfolder");
    let subfolder = subfolder.to_str().expect("subfolder");
    let data = tempfile::tempdir().expect("data");
    let store = store::open_app_sql_store(data.path()).expect("store");
    save_account_service(&store);
    store::set_ai_help_consent(&store, "/code/newer", "clone", "not a service", true, 1)
        .expect("unreadable choice");
    drop(store);
    let run = |arguments: &[&str]| common::json_command(data.path(), arguments);

    let (exit, reply) =
        run(&["ai", "consent", subfolder, "--allow", ADDRESS, "--model", "dear-model"]);
    assert_ne!(exit, 0, "{reply}");
    assert!(reply.to_string().contains(MODEL), "{reply}");
    let (exit, reply) = run(&["ai", "status"]);
    assert_eq!(exit, 0, "{reply}");
    assert_eq!(reply["result"]["consents"]["readable"], serde_json::json!([]), "{reply}");
    let unreadable = reply["result"]["consents"]["unreadable"].as_array().expect("unreadable");
    assert_eq!(unreadable.len(), 1, "{reply}");
    assert_eq!(unreadable[0]["repository_directory"], "/code/newer");
    let id = unreadable[0]["id"].as_str().expect("id");

    let (exit, reply) = run(&["ai", "consent", subfolder, "--allow", ADDRESS, "--model", MODEL]);
    assert_eq!(exit, 0, "{reply}");
    assert_eq!(reply["result"]["repository"], root, "{reply}");
    assert_eq!(reply["result"]["named_folder"], subfolder, "{reply}");
    assert_eq!(reply["result"]["scope"], "history", "{reply}");
    let (exit, reply) = run(&["ai", "forget", id]);
    assert_eq!(exit, 0, "{reply}");
    let (exit, reply) = run(&["ai", "forget", id]);
    assert_ne!(exit, 0, "{reply}");
    let (exit, reply) = run(&["ai", "status"]);
    assert_eq!(exit, 0, "{reply}");
    let consents = &reply["result"]["consents"];
    assert_eq!(consents["unreadable"], serde_json::json!([]), "{reply}");
    assert_eq!(consents["readable"].as_array().expect("readable").len(), 2, "{reply}");
    assert_eq!(consents["readable"][0]["repository_directory"], root, "{reply}");
}

#[test]
fn code_search_is_off_and_its_consent_is_refused_without_a_switch() {
    let fixture = common::repository();
    let root = fixture.path.to_str().expect("root");
    let data = tempfile::tempdir().expect("data");
    let store = store::open_app_sql_store(data.path()).expect("store");
    save_account_service(&store);
    drop(store);
    let run = |arguments: &[&str]| common::json_command(data.path(), arguments);
    let consent = ["ai", "consent", root, "--code-search", "--allow", ADDRESS, "--model", MODEL];

    let (exit, reply) = run(&["ai", "code-search"]);
    assert_eq!(exit, 0, "{reply}");
    assert_eq!(reply["result"]["model"], serde_json::Value::Null, "{reply}");
    let (exit, reply) = run(&consent);
    assert_ne!(exit, 0, "{reply}");

    let store = store::open_app_sql_store(data.path()).expect("store");
    let service = store::get_ai_help_settings(&store).expect("settings").service;
    let choice = CodeMeaningChoice { service, model: MODEL.to_owned(), dimensions: 8 };
    store::set_code_meaning_choice(&store, Some(&choice)).expect("choice");
    drop(store);
    let (exit, reply) = run(&consent);
    assert_eq!(exit, 0, "{reply}");
    assert_eq!(reply["result"]["scope"], "codeSearch", "{reply}");
    let (exit, reply) = run(&["ai", "code-search", "--off"]);
    assert_eq!(exit, 0, "{reply}");
    assert_eq!(reply["result"]["model"], serde_json::Value::Null, "{reply}");
}

#[test]
fn a_space_shares_no_code_index_until_it_is_switched_on() {
    let data = tempfile::tempdir().expect("data");
    let store = store::open_app_sql_store(data.path()).expect("store");
    let (space, genesis) = ([7; 16], [7; 32]);
    let stored = store::StoredSpace {
        genesis,
        head: genesis,
        seen: genesis,
        role: shared_types::SpaceRole::Admin,
        admin_work: None,
        unanswered_cuts: Vec::new(),
    };
    store::adopt_space(&store, &space, &stored, &[]).expect("space");
    drop(store);
    let run = |arguments: &[&str]| common::json_command(data.path(), arguments);
    let (exit, reply) = run(&["space", "list"]);
    assert_eq!(exit, 0, "{reply}");
    let id = reply["result"][0]["spaceId"].as_str().expect("id").to_owned();

    let shown = ["space", "code-index", id.as_str()];
    let switched = ["space", "code-index", id.as_str(), "on"];
    for (arguments, sharing) in [(&shown[..], "off"), (&switched[..], "on"), (&shown[..], "on")] {
        let (exit, reply) = run(arguments);
        assert_eq!(exit, 0, "{reply}");
        assert_eq!(reply["result"]["codeIndexSharing"], sharing, "{reply}");
    }
}
