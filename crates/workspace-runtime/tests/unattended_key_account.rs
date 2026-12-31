use shared_types::account_registry::{
    AccountCredentialReference, AccountId, AccountProfile, AccountRegistry, AccountToolKind,
    KeyAccountUse,
};
use workspace_runtime::agent_run_accounts::unattended_key_account;

const SUBSCRIPTION: &str = "11111111-1111-1111-1111-111111111111";
const KEY: &str = "22222222-2222-2222-2222-222222222222";

fn account(
    id: &str,
    credential: AccountCredentialReference,
    key_account_use: KeyAccountUse,
) -> AccountProfile {
    AccountProfile {
        id: AccountId::try_from(id.to_owned()).expect("account id"),
        tool: AccountToolKind::Antigravity,
        label: id.to_owned(),
        credential,
        enabled: true,
        concurrency_cap: 1,
        key_account_use,
        run_limit: None,
        created_at_unix_seconds: 1,
        updated_at_unix_seconds: 1,
    }
}

fn subscription() -> AccountProfile {
    let credential = AccountCredentialReference::SubscriptionProfile;
    account(SUBSCRIPTION, credential, KeyAccountUse::Unasked)
}

fn key(key_account_use: KeyAccountUse) -> AccountProfile {
    let handle = "keychain:unattended-test".to_owned();
    account(KEY, AccountCredentialReference::ApiKey { handle }, key_account_use)
}

fn chosen(accounts: Vec<AccountProfile>, pin: Option<&str>) -> Option<String> {
    let registry = AccountRegistry::new(accounts, Vec::new(), Vec::new()).expect("registry");
    let pin = pin.map(|pin| AccountId::try_from(pin.to_owned()).expect("account id"));
    unattended_key_account(&registry, pin.as_ref()).map(|found| found.id.as_str().to_owned())
}

#[test]
fn a_run_nobody_started_never_takes_the_subscription() {
    assert_eq!(chosen(vec![subscription()], None), None);
    assert_eq!(chosen(vec![subscription()], Some(SUBSCRIPTION)), None);
    for preference in [KeyAccountUse::WhenNeeded, KeyAccountUse::First] {
        let both = vec![subscription(), key(preference)];
        assert_eq!(chosen(both.clone(), None).as_deref(), Some(KEY));
        assert_eq!(chosen(both, Some(SUBSCRIPTION)), None);
    }
}

#[test]
fn a_run_nobody_started_takes_an_unchosen_key_only_when_it_is_named() {
    for preference in [KeyAccountUse::Unasked, KeyAccountUse::OnlyWhenChosen] {
        let both = vec![subscription(), key(preference)];
        assert_eq!(chosen(both.clone(), None), None);
        assert_eq!(chosen(both, Some(KEY)).as_deref(), Some(KEY));
    }
}
