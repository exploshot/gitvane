use shared_errors::AccountRegistryRejection as Rejection;
use shared_types::account_registry::{
    ACCOUNT_REGISTRY_SCHEMA_VERSION, AccountCredentialReference, AccountId, AccountProfile,
    AccountRegistry, AccountSelection, AccountToolKind, DEFAULT_ACCOUNT_CONCURRENCY_CAP,
    KeyAccountUse, RemoteRepositoryKey, RepositoryAccountOverride, ToolAccountSelection,
};

const ID_A: &str = "0f7a1c2d-3b4e-4f5a-8b9c-0d1e2f3a4b5c";
const ID_B: &str = "1a2b3c4d-5e6f-4a7b-8c9d-0e1f2a3b4c5d";
const ID_C: &str = "2b3c4d5e-6f7a-4b8c-9d0e-1f2a3b4c5d6e";
const CREATED_AT: i64 = 1_757_000_000;
const UPDATED_AT: i64 = 1_757_000_100;
const HANDLE: &str = "keychain:gitvane/account/codex-work";
const LEGACY_SCHEMA_VERSION: u16 = 1;

fn account_id(value: &str) -> AccountId {
    AccountId::try_from(value.to_owned()).unwrap()
}

fn profile(id: &str, tool: AccountToolKind) -> AccountProfile {
    AccountProfile {
        id: account_id(id),
        tool,
        label: format!("account {id}"),
        credential: AccountCredentialReference::ApiKey { handle: HANDLE.to_owned() },
        enabled: true,
        concurrency_cap: DEFAULT_ACCOUNT_CONCURRENCY_CAP,
        key_account_use: KeyAccountUse::Unasked,
        run_limit: None,
        created_at_unix_seconds: CREATED_AT,
        updated_at_unix_seconds: UPDATED_AT,
    }
}

fn selection(default_account: &str, fallbacks: &[&str]) -> AccountSelection {
    AccountSelection {
        default_account: account_id(default_account),
        fallbacks: fallbacks.iter().map(|entry| account_id(entry)).collect(),
    }
}

fn key(url: &str) -> RemoteRepositoryKey {
    RemoteRepositoryKey::parse(url).unwrap()
}

#[test]
fn ssh_and_https_remotes_normalise_to_the_same_key() {
    let forms = [
        "https://github.com/org/project.git",
        "https://github.com/org/project",
        "https://GitHub.com/Org/Project.git",
        "https://user@github.com/org/project.git",
        "ssh://git@github.com/org/project.git",
        "ssh://git@github.com:22/org/project.git",
        "git@github.com:org/project.git",
        "git@github.com:org/project",
        "  https://github.com/org/project.git/  ",
        // ".GIT" must strip case-insensitively, same as ".git".
        "https://github.com/org/project.GIT",
    ];
    assert!(forms.len() >= 9);
    let expected = key("https://github.com/org/project.git");
    assert_eq!(expected.host(), "github.com");
    assert_eq!(expected.owner(), "org");
    assert_eq!(expected.repo(), "project");
    assert_eq!(expected.as_key(), "github.com/org/project");
    for form in forms {
        assert_eq!(key(form), expected, "form {form}");
    }
}

#[test]
fn unsupported_remote_forms_are_rejected_with_typed_errors() {
    let cases: [(&str, Rejection); 9] = [
        ("http://github.com/org/project.git", Rejection::RemoteUrlUnsupportedScheme),
        ("git://github.com/org/project.git", Rejection::RemoteUrlUnsupportedScheme),
        ("file:///srv/git/project.git", Rejection::RemoteUrlUnsupportedScheme),
        ("/srv/git/project.git", Rejection::RemoteUrlUnsupportedScheme),
        ("https://github.com/project.git", Rejection::RemoteUrlMissingRepository),
        ("https:///org/project.git", Rejection::RemoteUrlMissingHost),
        ("https://github.com/org/project.git?ref=main", Rejection::RemoteUrlInvalidSegment),
        ("https://github.com/org/project.git#fragment", Rejection::RemoteUrlInvalidSegment),
        ("https://github.com/org/../project.git", Rejection::RemoteUrlInvalidSegment),
    ];
    assert!(cases.len() >= 8);
    for (url, expected) in cases {
        assert_eq!(RemoteRepositoryKey::parse(url), Err(expected), "url {url}");
    }
}

#[test]
fn account_ids_accept_only_canonical_lowercase_uuids() {
    assert_eq!(account_id(ID_A).as_str(), ID_A);
    let rejected = [
        "0F7A1C2D-3B4E-4F5A-8B9C-0D1E2F3A4B5C",
        "0f7a1c2d3b4e4f5a8b9c0d1e2f3a4b5c",
        "0f7a1c2d-3b4e-4f5a-8b9c-0d1e2f3a4b5",
        "0f7a1c2d-3b4e-4f5a-8b9c-0d1e2f3a4b5z",
        "",
    ];
    assert!(rejected.len() >= 4);
    for candidate in rejected {
        assert!(AccountId::try_from(candidate.to_owned()).is_err(), "candidate {candidate}");
    }
}

#[test]
fn credential_references_never_carry_a_secret_value() {
    let service = |url: &str| AccountCredentialReference::OpenAiCompatible {
        handle: HANDLE.to_owned(),
        url: url.to_owned(),
        model: "vendor/coder".to_owned(),
    };
    let cases = [
        (service("https://openrouter.ai/api/v1"), true),
        (service("http://openrouter.ai/api/v1"), false),
        (service("https://localhost/v1"), false),
        (service("https://127.0.0.1/v1"), false),
        (service("https://10.0.0.0x1/v1"), false),
        (service("https://user@openrouter.ai/v1"), false),
        (service("https://openrouter.ai/../v1"), false),
        (AccountCredentialReference::SubscriptionProfile, true),
        (AccountCredentialReference::ApiKey { handle: HANDLE.to_owned() }, true),
        (AccountCredentialReference::ApiKey { handle: "sk-live-secret".to_owned() }, false),
        (AccountCredentialReference::ApiKey { handle: "keychain:".to_owned() }, false),
        (AccountCredentialReference::Endpoint { url: "https://api.example.com".to_owned() }, true),
        (AccountCredentialReference::Endpoint { url: "http://127.0.0.1:11434".to_owned() }, true),
        (
            AccountCredentialReference::Endpoint { url: "http://example.com:11434".to_owned() },
            false,
        ),
        (
            AccountCredentialReference::Endpoint {
                url: "https://user:pass@api.example.com".to_owned(),
            },
            false,
        ),
    ];
    assert_eq!(cases.len(), 14);
    for (credential, accepted) in cases {
        assert_eq!(credential.validate().is_ok(), accepted, "credential {credential:?}");
    }
}

#[test]
fn a_registry_resolves_the_global_default_then_its_fallbacks() {
    let registry = AccountRegistry::new(
        vec![
            profile(ID_A, AccountToolKind::Codex),
            profile(ID_B, AccountToolKind::Codex),
            profile(ID_C, AccountToolKind::ClaudeCode),
        ],
        vec![ToolAccountSelection {
            tool: AccountToolKind::Codex,
            selection: selection(ID_A, &[ID_B]),
        }],
        Vec::new(),
    )
    .unwrap();
    assert_eq!(registry.schema_version(), ACCOUNT_REGISTRY_SCHEMA_VERSION);
    assert_eq!(registry.accounts().len(), 3);
    let resolved = registry.resolve(AccountToolKind::Codex, None).unwrap();
    assert_eq!(resolved.len(), 2);
    assert_eq!(resolved[0].id.as_str(), ID_A);
    assert_eq!(resolved[1].id.as_str(), ID_B);
    assert!(registry.resolve(AccountToolKind::ClaudeCode, None).unwrap().is_empty());
}

#[test]
fn a_repository_override_wins_over_the_global_default() {
    let repository = key("git@github.com:org/project.git");
    let registry = AccountRegistry::new(
        vec![profile(ID_A, AccountToolKind::Codex), profile(ID_B, AccountToolKind::Codex)],
        vec![ToolAccountSelection {
            tool: AccountToolKind::Codex,
            selection: selection(ID_A, &[ID_B]),
        }],
        vec![RepositoryAccountOverride {
            repository: repository.clone(),
            tool: AccountToolKind::Codex,
            selection: selection(ID_B, &[]),
        }],
    )
    .unwrap();
    let resolved = registry.resolve(AccountToolKind::Codex, Some(&repository)).unwrap();
    assert_eq!(resolved.len(), 1);
    assert_eq!(resolved[0].id.as_str(), ID_B);
    let other = key("https://github.com/org/other.git");
    let fallback = registry.resolve(AccountToolKind::Codex, Some(&other)).unwrap();
    assert_eq!(fallback.len(), 2);
    assert_eq!(fallback[0].id.as_str(), ID_A);
}

#[test]
fn a_disabled_account_drops_out_of_the_resolved_order() {
    let mut disabled = profile(ID_A, AccountToolKind::Codex);
    disabled.enabled = false;
    let registry = AccountRegistry::new(
        vec![disabled, profile(ID_B, AccountToolKind::Codex)],
        vec![ToolAccountSelection {
            tool: AccountToolKind::Codex,
            selection: selection(ID_A, &[ID_B]),
        }],
        Vec::new(),
    )
    .unwrap();
    let resolved = registry.resolve(AccountToolKind::Codex, None).unwrap();
    assert_eq!(resolved.len(), 1);
    assert_eq!(resolved[0].id.as_str(), ID_B);
}

#[test]
fn legacy_registry_profiles_migrate_to_the_default_concurrency_cap() {
    let registry =
        AccountRegistry::new(vec![profile(ID_A, AccountToolKind::Codex)], Vec::new(), Vec::new())
            .unwrap();
    let mut legacy = serde_json::to_value(&registry).unwrap();
    legacy["schemaVersion"] = serde_json::json!(LEGACY_SCHEMA_VERSION);
    legacy["accounts"][0].as_object_mut().unwrap().remove("concurrencyCap");
    let migrated: AccountRegistry = serde_json::from_value(legacy).unwrap();
    assert_eq!(migrated.schema_version(), ACCOUNT_REGISTRY_SCHEMA_VERSION);
    assert_eq!(migrated.accounts()[0].concurrency_cap, DEFAULT_ACCOUNT_CONCURRENCY_CAP);
}

#[test]
fn a_legacy_automatic_use_bool_migrates_to_the_key_account_use_enum() {
    let registry =
        AccountRegistry::new(vec![profile(ID_A, AccountToolKind::Codex)], Vec::new(), Vec::new())
            .unwrap();
    let cases = [(true, KeyAccountUse::WhenNeeded), (false, KeyAccountUse::Unasked)];
    assert_eq!(cases.len(), 2);
    for (automatic_use, expected) in cases {
        let mut legacy = serde_json::to_value(&registry).unwrap();
        let account = legacy["accounts"][0].as_object_mut().unwrap();
        account.remove("keyAccountUse");
        account.insert("automaticUse".to_owned(), serde_json::json!(automatic_use));
        let migrated: AccountRegistry = serde_json::from_value(legacy).unwrap();
        assert_eq!(
            migrated.accounts()[0].key_account_use,
            expected,
            "automaticUse {automatic_use}"
        );
    }
}

#[test]
fn a_registry_round_trips_through_json_and_refuses_a_foreign_schema() {
    let repository = key("https://github.com/org/project.git");
    let registry = AccountRegistry::new(
        vec![profile(ID_A, AccountToolKind::Codex)],
        vec![ToolAccountSelection {
            tool: AccountToolKind::Codex,
            selection: selection(ID_A, &[]),
        }],
        vec![RepositoryAccountOverride {
            repository,
            tool: AccountToolKind::Codex,
            selection: selection(ID_A, &[]),
        }],
    )
    .unwrap();
    let encoded = serde_json::to_string(&registry).unwrap();
    assert!(encoded.contains("repositoryOverrides"));
    assert!(!encoded.contains("repositoryPath"));
    let decoded: AccountRegistry = serde_json::from_str(&encoded).unwrap();
    assert_eq!(decoded, registry);

    let bumped = encoded.replace(
        &format!("\"schemaVersion\":{ACCOUNT_REGISTRY_SCHEMA_VERSION}"),
        "\"schemaVersion\":99",
    );
    assert_ne!(bumped, encoded);
    let refused = serde_json::from_str::<AccountRegistry>(&bumped).unwrap_err().to_string();
    assert!(refused.contains("99"), "message {refused}");

    let unknown_field = encoded.replace("\"accounts\":", "\"extra\":1,\"accounts\":");
    assert!(serde_json::from_str::<AccountRegistry>(&unknown_field).is_err());
}
