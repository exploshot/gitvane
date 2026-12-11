use serde_json::Value;
use shared_errors::Result;

use super::identity::{AccountId, AccountScope};
use crate::token_scope::account_mismatch;
use crate::wire;

const ACCOUNT_ID_FIELD: &str = "id";

pub(crate) fn verify_account(value: &Value, scope: &AccountScope) -> Result<AccountId> {
    let account = AccountId::new(&wire::count(value, ACCOUNT_ID_FIELD)?.to_string())?;
    if &account != scope.account() {
        return Err(account_mismatch(scope.instance().kind()));
    }
    Ok(account)
}
