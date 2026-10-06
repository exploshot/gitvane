use workspace_runtime::model_providers::{
    ModelProviderAccount, ModelProviderLane, ModelProviderSnapshot,
};

#[test]
fn model_provider_snapshot_omits_credential_references() {
    let snapshot = ModelProviderSnapshot {
        accounts: vec![ModelProviderAccount {
            id: "account-1".to_owned(),
            tool: shared_types::account_registry::AccountToolKind::Codex,
            label: "Work".to_owned(),
            lane: ModelProviderLane::Subscription,
            enabled: true,
            concurrency_cap: 1,
            model_families: vec!["codex".to_owned()],
            running: 0,
            cooling: None,
        }],
        available_capacity: 1,
        cooling_capacity: 0,
    };
    let value = serde_json::to_value(snapshot).expect("serialize provider snapshot");
    let accounts = value["accounts"].as_array().expect("account array");
    assert_eq!(accounts.len(), 1);
    let fields = accounts[0].as_object().expect("account object");
    assert!(!fields.contains_key("credential"));
    assert!(!fields.contains_key("handle"));
    assert!(!fields.contains_key("url"));
    assert!(fields.contains_key("cooling"));
}
