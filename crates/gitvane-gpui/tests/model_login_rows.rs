use gitvane_core::antigravity::AntigravityAvailability;
use gitvane_core::model_providers::ModelProviderSnapshot;
use gitvane_gpui::copy;
use gitvane_gpui::model::{ManagedCommand, ModelLogin, model_provider_rows};
use shared_types::account_registry::AccountToolKind;

const PAGE: &str = "https://claude.com/cai/oauth/authorize";

#[test]
fn a_waiting_sign_in_offers_the_page_once_the_address_is_known() {
    let snapshot = ModelProviderSnapshot {
        revision: String::new(),
        accounts: Vec::new(),
        available_capacity: 0,
        cooling_capacity: 0,
        claude_available: Some(true),
        codex_available: Some(true),
        antigravity: AntigravityAvailability::Ready,
    };
    let login = ModelLogin {
        account_id: "account".to_owned(),
        tool: AccountToolKind::ClaudeCode,
        connecting: true,
        terminal_fallback: false,
        sign_in_url: None,
        page_url: Some(PAGE.to_owned()),
    };
    let rows = model_provider_rows(&snapshot, &[login]).expect("rows");
    let offered = rows
        .iter()
        .flat_map(|row| &row.actions)
        .filter(|action| action.label == copy::MODEL_ACTION_OPEN_SIGN_IN)
        .map(|action| &action.command)
        .collect::<Vec<_>>();
    assert_eq!(offered, [&ManagedCommand::OpenLink(PAGE.to_owned())]);
}
