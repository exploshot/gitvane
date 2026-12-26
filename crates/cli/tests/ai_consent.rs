use shared_types::account_registry::{
    AccountCredentialReference, AccountId, AccountProfile, AccountToolKind, KeyAccountUse,
};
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
            store::AccountRegistryMutation::Add(AccountProfile {
                id: id.clone(),
                tool: AccountToolKind::Codex,
                label: "AI help account".to_owned(),
                credential: AccountCredentialReference::OpenAiCompatible {
                    handle: format!("keychain:{ACCOUNT_ID}"),
                    url: ADDRESS.to_owned(),
                    model: MODEL.to_owned(),
                },
                enabled: true,
                concurrency_cap: 1,
                key_account_use: KeyAccountUse::Unasked,
                run_limit: None,
                created_at_unix_seconds: 1,
                updated_at_unix_seconds: 1,
            }),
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
