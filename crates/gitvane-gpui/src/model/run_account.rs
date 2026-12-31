use gitvane_core::agent_run_setup::run_account_profiles;
use gitvane_core::antigravity::AntigravityAvailability;
use shared_errors::{Error, Result};
use shared_types::account_registry::{
    AccountId, AccountProfile, AccountRegistry, AccountToolKind, KeyAccountUse, RunSpendingLimit,
};
use workspace_runtime::flows::FlowAgent;

use crate::copy;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunAccount {
    pub id: AccountId,
    pub name: String,
    pub plain_name: String,
    pub limit: Option<RunSpendingLimit>,
    pub automatic: bool,
    pub person_only: bool,
}

impl RunAccount {
    pub fn of(account: &AccountProfile, missing: Option<&'static str>) -> Result<Self> {
        Ok(Self {
            id: account.id.clone(),
            name: copy::run_account_name(account, missing),
            plain_name: copy::run_account_name(account, None),
            limit: account
                .run_spending_limit()
                .map_err(|reason| Error::AccountRegistry { reason })?,
            automatic: matches!(
                account.key_account_use,
                KeyAccountUse::WhenNeeded | KeyAccountUse::First
            ),
            person_only: account.tool == AccountToolKind::Antigravity && !account.paid_by_key(),
        })
    }
}

fn unavailable(antigravity: AntigravityAvailability) -> Option<::texts::Text> {
    match antigravity {
        AntigravityAvailability::Ready => None,
        AntigravityAvailability::DownloadRequired => {
            Some(copy::MODEL_ANTIGRAVITY_DOWNLOAD_REQUIRED)
        }
        AntigravityAvailability::LauncherRequired => {
            Some(copy::MODEL_ANTIGRAVITY_LAUNCHER_REQUIRED)
        }
    }
}

pub fn run_accounts(
    registry: &AccountRegistry,
    antigravity: AntigravityAvailability,
) -> Result<Vec<RunAccount>> {
    run_account_profiles(registry)
        .map(|account| {
            let missing = (account.tool == AccountToolKind::Antigravity)
                .then(|| unavailable(antigravity))
                .flatten();
            RunAccount::of(account, missing.map(|text| text.as_str()))
        })
        .collect()
}

pub fn account_name<'a>(accounts: &'a [RunAccount], id: &AccountId) -> &'a str {
    match accounts.iter().find(|account| &account.id == id) {
        Some(account) => &account.name,
        None => copy::RUN_ACCOUNT_MISSING.as_str(),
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
