use gitvane_core::antigravity::AntigravityAvailability;
use shared_types::account_registry::{
    AccountCredentialReference, AccountId, AccountRegistry, AccountToolKind,
};
use workspace_runtime::agent_run_accounts::account_usable;
use workspace_runtime::flows::FlowAgent;

use crate::copy;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunAccount {
    pub id: AccountId,
    pub name: String,
}

fn unavailable(antigravity: AntigravityAvailability) -> Option<&'static str> {
    match antigravity {
        AntigravityAvailability::Ready => None,
        AntigravityAvailability::DownloadRequired => {
            Some(copy::MODEL_ANTIGRAVITY_DOWNLOAD_REQUIRED)
        }
        AntigravityAvailability::GuestImageOutdated => Some(copy::MODEL_ANTIGRAVITY_IMAGE_OUTDATED),
    }
}

pub fn run_accounts(
    registry: &AccountRegistry,
    antigravity: AntigravityAvailability,
) -> Vec<RunAccount> {
    registry
        .accounts()
        .iter()
        .filter(|account| {
            account.enabled
                && account_usable(account)
                && !matches!(account.credential, AccountCredentialReference::Endpoint { .. })
        })
        .map(|account| {
            let missing = (account.tool == AccountToolKind::Antigravity)
                .then(|| unavailable(antigravity))
                .flatten();
            RunAccount { id: account.id.clone(), name: copy::run_account_name(account, missing) }
        })
        .collect()
}

pub fn account_name<'a>(accounts: &'a [RunAccount], id: &AccountId) -> &'a str {
    match accounts.iter().find(|account| &account.id == id) {
        Some(account) => &account.name,
        None => copy::RUN_ACCOUNT_MISSING,
    }
}

pub fn agent_name<'a>(value: &'a str, accounts: &'a [RunAccount]) -> &'a str {
    match FlowAgent::parse(value) {
        Ok(FlowAgent::Account(id)) => account_name(accounts, &id),
        Ok(FlowAgent::Automatic | FlowAgent::Chosen { .. }) | Err(_) => {
            copy::flow_agent_label(value)
        }
    }
}
