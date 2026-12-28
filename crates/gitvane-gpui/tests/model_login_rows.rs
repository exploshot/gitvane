use gitvane_core::antigravity::AntigravityAvailability;
use gitvane_core::model_providers::{
    ModelProviderAccount, ModelProviderAvailability, ModelProviderLane, ModelProviderSnapshot,
};
use gitvane_gpui::copy;
use gitvane_gpui::model::{ManagedCommand, ModelLogin, model_provider_rows};
use shared_types::account_registry::{AccountToolKind, KeyAccountUse, LoginEmail};

const PAGE: &str = "https://claude.com/cai/oauth/authorize";

const ACCOUNT: &str = "account";

fn snapshot(accounts: Vec<ModelProviderAccount>) -> ModelProviderSnapshot {
    ModelProviderSnapshot {
        revision: String::new(),
        accounts,
        available_capacity: 0,
        cooling_capacity: 0,
        claude_available: Some(true),
        codex_available: Some(true),
        antigravity: AntigravityAvailability::Ready,
    }
}

fn account() -> ModelProviderAccount {
    ModelProviderAccount {
        id: ACCOUNT.to_owned(),
        tool: AccountToolKind::ClaudeCode,
        label: "Claude Code".to_owned(),
        lane: ModelProviderLane::Subscription,
        enabled: true,
        concurrency_cap: 1,
        model_families: Vec::new(),
        running: 0,
        cooling: None,
        availability: ModelProviderAvailability::SignedOut,
        login_command: None,
        login_email: LoginEmail::Absent,
        automatic_use: false,
        key_account_use: KeyAccountUse::Unasked,
        run_limit: None,
        service_url: None,
        model: None,
        key_check: None,
        key_refusal: None,
    }
}

fn waiting() -> ModelLogin {
    ModelLogin {
        account_id: ACCOUNT.to_owned(),
        tool: AccountToolKind::ClaudeCode,
        new_account: true,
        terminal_fallback: false,
        sign_in_url: None,
        sign_in_step: None,
        page_url: Some(PAGE.to_owned()),
    }
}

#[test]
fn a_waiting_sign_in_offers_the_page_once_the_address_is_known() {
    let rows = model_provider_rows(&snapshot(Vec::new()), &[waiting()]).expect("rows");
    let offered = rows
        .iter()
        .flat_map(|row| &row.actions)
        .filter(|action| action.label == copy::MODEL_ACTION_OPEN_SIGN_IN)
        .map(|action| &action.command)
        .collect::<Vec<_>>();
    assert_eq!(offered, [&ManagedCommand::OpenLink(PAGE.to_owned())]);
}

#[test]
fn only_a_new_sign_in_keeps_its_account_off_the_list() {
    for (new_account, listed) in [(true, false), (false, true)] {
        let login = ModelLogin { new_account, ..waiting() };
        let rows = model_provider_rows(&snapshot(vec![account()]), &[login]).expect("rows");
        assert_eq!(rows.iter().any(|row| row.id == ACCOUNT), listed);
    }
}
