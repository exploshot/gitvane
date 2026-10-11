use gitvane_core::model_providers::{
    ModelProviderAccount, ModelProviderAvailability, ModelProviderLane, ModelProviderSnapshot,
};

#[test]
fn model_provider_snapshot_omits_credential_references() {
    let snapshot = ModelProviderSnapshot {
        revision: "revision".to_owned(),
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
            availability: ModelProviderAvailability::Ready,
            login_command: None,
        }],
        available_capacity: 1,
        cooling_capacity: 0,
        claude_available: true,
        codex_available: true,
    };
    let value = serde_json::to_value(snapshot).expect("serialize provider snapshot");
    let accounts = value["accounts"].as_array().expect("account array");
    assert_eq!(accounts.len(), 1);
    let fields = accounts[0].as_object().expect("account object");
    assert!(!fields.contains_key("credential"));
    assert!(!fields.contains_key("handle"));
    assert!(!fields.contains_key("url"));
    assert!(fields.contains_key("cooling"));
    assert_eq!(fields["availability"], "ready");
}

#[test]
fn model_provider_snapshot_serializes_unreachable_without_endpoint() {
    let account = ModelProviderAccount {
        id: "account-1".to_owned(),
        tool: shared_types::account_registry::AccountToolKind::Codex,
        label: "Local".to_owned(),
        lane: ModelProviderLane::Local,
        enabled: true,
        concurrency_cap: 1,
        model_families: vec!["codex".to_owned()],
        running: 0,
        cooling: None,
        availability: ModelProviderAvailability::Unreachable,
        login_command: None,
    };
    let value = serde_json::to_value(account).expect("serialize account");
    assert_eq!(value["availability"], "unreachable");
    assert!(value.get("credential").is_none());
    assert!(value.get("url").is_none());
}

#[test]
fn subscription_login_state_carries_only_a_terminal_command() {
    let account = ModelProviderAccount {
        id: "account-1".to_owned(),
        tool: shared_types::account_registry::AccountToolKind::Codex,
        label: "Work".to_owned(),
        lane: ModelProviderLane::Subscription,
        enabled: true,
        concurrency_cap: 1,
        model_families: vec!["codex".to_owned()],
        running: 0,
        cooling: None,
        availability: ModelProviderAvailability::SignedOut,
        login_command: Some("CODEX_HOME='/tmp/profile' codex login".to_owned()),
    };
    let value = serde_json::to_value(account).expect("serialize account");
    assert_eq!(value["availability"], "signedOut");
    assert_eq!(value["loginCommand"], "CODEX_HOME='/tmp/profile' codex login");
    assert!(value.get("credential").is_none());
}
