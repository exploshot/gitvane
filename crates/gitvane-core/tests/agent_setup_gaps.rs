use gitvane_core::model_providers::{AgentSetupGap, agent_setup_gaps};
use shared_types::account_registry::{
    AccountCredentialReference, AccountId, AccountProfile, AccountRegistry, AccountToolKind,
    KeyAccountUse,
};
use shared_types::{AgentSettingsStatus, RepositoryAgentChoice};

const ACCOUNT_ID: &str = "00000000-0000-0000-0000-0000000000b1";
const ACCOUNT_TIMESTAMP: i64 = 1;

fn status_without_guest() -> AgentSettingsStatus {
    AgentSettingsStatus {
        codex_installed: None,
        claude_code_installed: None,
        antigravity_installed: None,
        effective_backend: None,
        fallback_reason: None,
        mcp_endpoint_enabled: false,
        mcp_endpoint_address: None,
    }
}

fn connected_account() -> AccountProfile {
    AccountProfile {
        id: AccountId::try_from(ACCOUNT_ID.to_owned()).expect("valid account id"),
        tool: AccountToolKind::Codex,
        label: "Codex".to_owned(),
        credential: AccountCredentialReference::SubscriptionProfile,
        enabled: true,
        concurrency_cap: 1,
        key_account_use: KeyAccountUse::Unasked,
        run_limit: None,
        created_at_unix_seconds: ACCOUNT_TIMESTAMP,
        updated_at_unix_seconds: ACCOUNT_TIMESTAMP,
    }
}

#[tokio::test]
async fn not_allowed_choice_reports_no_gaps_even_without_a_provider() {
    let registry = AccountRegistry::empty();
    let gaps = agent_setup_gaps(
        &registry,
        &status_without_guest(),
        Some(RepositoryAgentChoice::NotAllowed),
    )
    .await
    .expect("the not-allowed choice never looks up the host CLI");
    assert_eq!(gaps, Vec::new());
}

#[tokio::test]
async fn unset_choice_only_checks_the_model_provider() {
    let empty = AccountRegistry::empty();
    let missing = agent_setup_gaps(&empty, &status_without_guest(), None)
        .await
        .expect("the unset choice never looks up the host CLI");
    assert_eq!(missing, vec![AgentSetupGap::ModelProvider]);

    let connected =
        AccountRegistry::new(vec![connected_account()], Vec::new(), Vec::new()).expect("registry");
    let ready = agent_setup_gaps(&connected, &status_without_guest(), None)
        .await
        .expect("the unset choice never looks up the host CLI");
    assert_eq!(ready, Vec::new());
}

#[tokio::test]
async fn host_choice_needs_the_connected_accounts_own_tool() {
    let connected =
        AccountRegistry::new(vec![connected_account()], Vec::new(), Vec::new()).expect("registry");
    let mut status = status_without_guest();
    status.claude_code_installed = Some(true);
    status.codex_installed = Some(false);
    let gaps = agent_setup_gaps(&connected, &status, Some(RepositoryAgentChoice::OnThisComputer))
        .await
        .expect("the host choice looks up the connected account's tool");
    assert_eq!(gaps, vec![AgentSetupGap::HostCli]);
}
