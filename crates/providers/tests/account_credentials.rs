use std::any::Any;
use std::sync::Once;

use keyring::credential::{Credential, CredentialApi, CredentialBuilderApi};
use keyring::mock::MockCredential;
use providers::accounts::{
    account_profile_directory, load_account_credential, materialize_account_profile_directory,
    select_account, ACCOUNT_PROFILES_ROOT_SUBDIR, ACCOUNT_REFERENCE_FILE_NAME,
};
use shared_errors::{AccountRegistryRejection, Error};
use shared_types::account_registry::{
    AccountCredentialReference, AccountId, AccountProfile, AccountRegistry, AccountSelection,
    AccountToolKind, RemoteRepositoryKey, RepositoryAccountOverride, ToolAccountSelection,
};

const KEYCHAIN_SERVICE: &str = "com.gitvane.account-registry.credential.v1";
static INITIALIZE: Once = Once::new();

struct FixtureBuilder;

impl CredentialBuilderApi for FixtureBuilder {
    fn build(
        &self,
        target: Option<&str>,
        service: &str,
        user: &str,
    ) -> keyring::Result<Box<Credential>> {
        assert!(target.is_none());
        assert_eq!(service, KEYCHAIN_SERVICE);
        let credential = MockCredential::default();
        match user {
            "present" => credential.set_secret(b"top-secret-handle-value")?,
            "absent" => {}
            _ => panic!("unrecognized keychain fixture user"),
        }
        Ok(Box::new(credential))
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

fn install_mock_keychain() {
    INITIALIZE.call_once(|| keyring::set_default_credential_builder(Box::new(FixtureBuilder)));
}

fn account_id(seed: u8) -> AccountId {
    let uuid = format!("00000000-0000-0000-0000-{seed:012}");
    AccountId::try_from(uuid).expect("fixture uuid must be canonical")
}

fn profile(
    seed: u8,
    tool: AccountToolKind,
    credential: AccountCredentialReference,
    enabled: bool,
) -> AccountProfile {
    AccountProfile {
        id: account_id(seed),
        tool,
        label: format!("account-{seed}"),
        credential,
        enabled,
        created_at_unix_seconds: 1,
        updated_at_unix_seconds: 1,
    }
}

fn selection(default_account: &AccountProfile, fallbacks: &[&AccountProfile]) -> AccountSelection {
    AccountSelection {
        default_account: default_account.id.clone(),
        fallbacks: fallbacks.iter().map(|account| account.id.clone()).collect(),
    }
}

#[test]
fn repository_override_beats_global_default_beats_fallback() {
    let default_account = profile(
        1,
        AccountToolKind::ClaudeCode,
        AccountCredentialReference::SubscriptionProfile,
        true,
    );
    let fallback_account = profile(
        2,
        AccountToolKind::ClaudeCode,
        AccountCredentialReference::SubscriptionProfile,
        true,
    );
    let override_account = profile(
        3,
        AccountToolKind::ClaudeCode,
        AccountCredentialReference::SubscriptionProfile,
        true,
    );
    let repository = RemoteRepositoryKey::parse("https://github.com/acme/widgets")
        .expect("fixture remote url must parse");
    let registry = AccountRegistry::new(
        vec![default_account.clone(), fallback_account.clone(), override_account.clone()],
        vec![ToolAccountSelection {
            tool: AccountToolKind::ClaudeCode,
            selection: selection(&default_account, &[&fallback_account]),
        }],
        vec![RepositoryAccountOverride {
            repository: repository.clone(),
            tool: AccountToolKind::ClaudeCode,
            selection: selection(&override_account, &[]),
        }],
    )
    .expect("fixture registry must validate");

    let with_override = select_account(&registry, AccountToolKind::ClaudeCode, Some(&repository))
        .expect("override selection must resolve");
    assert_eq!(with_override.id, override_account.id);

    let without_override = select_account(&registry, AccountToolKind::ClaudeCode, None)
        .expect("global default selection must resolve");
    assert_eq!(without_override.id, default_account.id);

    let disabled_default = profile(
        1,
        AccountToolKind::ClaudeCode,
        AccountCredentialReference::SubscriptionProfile,
        false,
    );
    let fallback_engaged = AccountRegistry::new(
        vec![disabled_default, fallback_account.clone(), override_account],
        vec![ToolAccountSelection {
            tool: AccountToolKind::ClaudeCode,
            selection: selection(&default_account, &[&fallback_account]),
        }],
        Vec::new(),
    )
    .expect("fixture registry with a disabled default must still validate");
    let via_fallback = select_account(&fallback_engaged, AccountToolKind::ClaudeCode, None)
        .expect("fallback selection must resolve once the default is disabled");
    assert_eq!(via_fallback.id, fallback_account.id);
}

#[test]
fn missing_selection_is_a_typed_refusal_not_a_default() {
    let lone_account =
        profile(4, AccountToolKind::Codex, AccountCredentialReference::SubscriptionProfile, true);
    let registry = AccountRegistry::new(vec![lone_account], Vec::new(), Vec::new())
        .expect("fixture registry must validate");

    let outcome = select_account(&registry, AccountToolKind::Codex, None);
    assert!(matches!(
        outcome,
        Err(Error::AccountRegistry {
            reason: AccountRegistryRejection::NoEligibleAccount { tool: "codex" }
        })
    ));
}

#[test]
fn profile_directories_are_uuid_named_and_contained_in_the_configured_root() {
    let fixtures = [
        profile(
            5,
            AccountToolKind::ClaudeCode,
            AccountCredentialReference::SubscriptionProfile,
            true,
        ),
        profile(6, AccountToolKind::Codex, AccountCredentialReference::SubscriptionProfile, true),
    ];
    assert!(fixtures.len() >= 2, "population assertion: need at least two tool fixtures");

    let root = tempfile::tempdir().expect("temp root must be creatable");
    for account in &fixtures {
        let directory = account_profile_directory(root.path(), account)
            .expect("profile directory must resolve inside the configured root");
        let expected = root
            .path()
            .join(ACCOUNT_PROFILES_ROOT_SUBDIR)
            .join(match account.tool {
                AccountToolKind::ClaudeCode => "claude-code",
                AccountToolKind::Codex => "codex",
            })
            .join(account.directory_name());
        assert_eq!(directory, expected);
        assert!(directory.starts_with(root.path()));
        assert!(directory
            .file_name()
            .expect("named directory")
            .to_string_lossy()
            .starts_with("account-"));
    }
}

#[test]
fn materialized_reference_file_never_carries_the_credential_secret() {
    let secret_marker = "top-secret-handle-value-should-never-be-written";
    let account = profile(
        7,
        AccountToolKind::Codex,
        AccountCredentialReference::ApiKey { handle: format!("keychain:{secret_marker}") },
        true,
    );
    let root = tempfile::tempdir().expect("temp root must be creatable");

    let directory = materialize_account_profile_directory(root.path(), &account)
        .expect("materialization must succeed");
    let entries: Vec<_> =
        std::fs::read_dir(&directory).expect("materialized directory must be readable").collect();
    assert_eq!(entries.len(), 1, "exactly one reference file must be written");

    let written_path = directory.join(ACCOUNT_REFERENCE_FILE_NAME);
    let written = std::fs::read(&written_path).expect("reference file must be readable");
    let written_text = String::from_utf8(written).expect("reference file must be utf8 json");
    assert!(!written_text.contains(secret_marker));
    assert!(!written_text.contains("keychain:"));
    assert!(written_text.contains(account.id.as_str()));
}

#[test]
fn api_key_lane_resolves_through_the_os_keychain_without_leaking_the_secret() {
    install_mock_keychain();
    let present = profile(
        8,
        AccountToolKind::ClaudeCode,
        AccountCredentialReference::ApiKey { handle: "keychain:present".to_owned() },
        true,
    );
    let root = tempfile::tempdir().expect("temp root must be creatable");
    let resolved = load_account_credential(&present, root.path())
        .expect("a present keychain entry must resolve");
    match resolved {
        providers::accounts::ResolvedAccountCredential::ApiKey { token } => {
            assert_eq!(format!("{token:?}"), "<redacted>");
        }
        other => panic!("expected an api key credential, got {other:?}"),
    }

    let absent = profile(
        9,
        AccountToolKind::ClaudeCode,
        AccountCredentialReference::ApiKey { handle: "keychain:absent".to_owned() },
        true,
    );
    let missing = load_account_credential(&absent, root.path());
    assert!(matches!(missing, Err(Error::Provider { .. })));
}
