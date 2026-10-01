// see NGG-226: credential owner and deterministic reference tests.
use std::collections::BTreeSet;

use providers::contract::{
    auth::{ApiToken, AuthScheme, BoundCredential},
    credential_owner::{
        API_KEYCHAIN_SERVICE, CREDENTIAL_OWNER_DOMAIN_TAG, CREDENTIAL_OWNER_HASH_HEX_LEN,
        CREDENTIAL_OWNER_PREFIX_LEN, CREDENTIAL_OWNER_REFERENCE_LEN,
        CREDENTIAL_OWNER_REFERENCE_PREFIX, CredentialOwner, CredentialOwnerKind,
        OAUTH_KEYCHAIN_SERVICE,
    },
    identity::{
        AccountId, AccountScope, Deployment, ProviderInstance, ProviderKind, RemoteRepositoryId,
    },
    sync::PullRequestSyncCursor,
};
use providers::transport::origin::InstanceOrigin;
use sha2::{Digest, Sha256};

fn make_test_instance(api_url: &str, web_url: &str) -> ProviderInstance {
    ProviderInstance::new(
        ProviderKind::GitHub,
        Deployment::Cloud,
        InstanceOrigin::parse(api_url).unwrap(),
        InstanceOrigin::parse(web_url).unwrap(),
    )
}

fn make_test_scope(api_url: &str, web_url: &str, account: &str) -> AccountScope {
    AccountScope::new(make_test_instance(api_url, web_url), AccountId::new(account).unwrap())
}

#[test]
fn fixed_literal_service_and_independent_fingerprint_vector() {
    let scope = make_test_scope("https://api.github.com", "https://github.com", "octocat");
    let owner = CredentialOwner::for_api(&scope);

    // see NGG-226: verify exact known existing service tuple.
    let expected_service = "com.gitvane.provider.api-token.v1:github|https://api.github.com:443";
    let expected_account = "octocat";
    assert_eq!(owner.service(), expected_service);
    assert_eq!(owner.account(), expected_account);
    assert_eq!(owner.tuple(), (expected_service, expected_account));
    assert_eq!(owner.kind(), CredentialOwnerKind::ApiToken);

    // see NGG-226: verify protocol domain constants and length budgets.
    assert_eq!(API_KEYCHAIN_SERVICE, "com.gitvane.provider.api-token.v1");
    assert_eq!(OAUTH_KEYCHAIN_SERVICE, "com.gitvane.provider.oauth-credential.v1");
    assert_eq!(CREDENTIAL_OWNER_DOMAIN_TAG, b"com.gitvane.provider.credential-owner.v1");
    assert_eq!(CREDENTIAL_OWNER_REFERENCE_PREFIX, "keychain:owner-v1-");
    assert_eq!(CREDENTIAL_OWNER_PREFIX_LEN, 18);
    assert_eq!(CREDENTIAL_OWNER_HASH_HEX_LEN, 64);
    assert_eq!(CREDENTIAL_OWNER_REFERENCE_LEN, 82);

    // see NGG-226: independent manual SHA256 computation of tuple vector.
    let mut manual = Sha256::new();
    manual.update(b"com.gitvane.provider.credential-owner.v1");
    manual.update((expected_service.len() as u64).to_be_bytes());
    manual.update(expected_service.as_bytes());
    manual.update((expected_account.len() as u64).to_be_bytes());
    manual.update(expected_account.as_bytes());
    let expected_fingerprint = format!("{:x}", manual.finalize());
    let expected_reference = format!("keychain:owner-v1-{expected_fingerprint}");

    let actual_fingerprint = owner.fingerprint().unwrap();
    let actual_reference = owner.reference().unwrap();

    assert_eq!(
        actual_fingerprint,
        "905f8fcb653e0861d422cd3052f3a9cf22da0bd68bd094958b019041e89032be"
    );
    assert_eq!(actual_fingerprint, expected_fingerprint);
    assert_eq!(actual_reference, expected_reference);
    assert_eq!(actual_reference.len(), 82);
    assert!(actual_reference.len() <= 160);
    assert!(actual_reference.is_ascii());
}

#[test]
fn oauth_owner_derivation_matches_exact_tuple() {
    let scope = make_test_scope("https://api.github.com", "https://github.com", "octocat");
    let owner_api = CredentialOwner::for_api(&scope);
    let owner_oauth = CredentialOwner::for_oauth(&scope);

    let expected_oauth_service =
        "com.gitvane.provider.oauth-credential.v1:github|https://api.github.com:443";
    assert_eq!(owner_oauth.service(), expected_oauth_service);
    assert_eq!(owner_oauth.account(), "octocat");
    assert_eq!(owner_oauth.kind(), CredentialOwnerKind::OAuthCredential);

    assert_ne!(owner_api.service(), owner_oauth.service());
    assert_ne!(owner_api.reference().unwrap(), owner_oauth.reference().unwrap());
}

#[test]
fn unicode_and_long_account_bounded_results() {
    let instance = make_test_instance("https://api.github.com", "https://github.com");
    let long_account = "a".repeat(255);
    let accounts = vec![
        AccountId::new("dev_🦀_engineer").unwrap(),
        AccountId::new(&long_account).unwrap(),
        AccountId::new("standard-user").unwrap(),
    ];

    let population = accounts.len();
    assert!(population >= 3);

    let mut distinct_references = BTreeSet::new();
    for account in accounts {
        let scope = AccountScope::new(instance.clone(), account);
        let owner = CredentialOwner::for_api(&scope);
        let reference = owner.reference().unwrap();

        assert_eq!(reference.len(), CREDENTIAL_OWNER_REFERENCE_LEN);
        assert!(reference.len() <= 160);
        assert!(reference.is_ascii());
        assert!(reference.starts_with(CREDENTIAL_OWNER_REFERENCE_PREFIX));
        assert!(distinct_references.insert(reference));
    }

    assert_eq!(distinct_references.len(), population);
}

#[test]
fn web_origin_variation_preserves_owner_while_auth_checks_full_scope() {
    let scope_a = make_test_scope("https://api.github.com", "https://github.com", "octocat");
    let scope_b =
        make_test_scope("https://api.github.com", "https://ghe-web.internal.corp", "octocat");

    // see NGG-226: web_origin variation preserves identical owner.
    // Full AccountScope checks remain separate.
    assert!(scope_a.isolates(&scope_b));
    assert_ne!(scope_a.instance().web_origin(), scope_b.instance().web_origin());

    let owner_a = CredentialOwner::for_api(&scope_a);
    let owner_b = CredentialOwner::for_api(&scope_b);

    assert_eq!(owner_a.service(), owner_b.service());
    assert_eq!(owner_a.account(), owner_b.account());
    assert_eq!(owner_a.fingerprint().unwrap(), owner_b.fingerprint().unwrap());
    assert_eq!(owner_a.reference().unwrap(), owner_b.reference().unwrap());
}

#[test]
fn reference_distinguishes_api_oauth_host_and_account() {
    let scope_github_cloud_octocat =
        make_test_scope("https://api.github.com", "https://github.com", "octocat");
    let scope_github_ghe_octocat =
        make_test_scope("https://ghe.company.com", "https://ghe.company.com", "octocat");
    let scope_github_cloud_hubot =
        make_test_scope("https://api.github.com", "https://github.com", "hubot");

    let cases = vec![
        CredentialOwner::for_api(&scope_github_cloud_octocat),
        CredentialOwner::for_oauth(&scope_github_cloud_octocat),
        CredentialOwner::for_api(&scope_github_ghe_octocat),
        CredentialOwner::for_api(&scope_github_cloud_hubot),
    ];

    let population = cases.len();
    assert!(population >= 4);

    let mut distinct_references = BTreeSet::new();
    for owner in &cases {
        let reference = owner.reference().unwrap();
        assert_eq!(reference.len(), 82);
        assert!(distinct_references.insert(reference));
    }

    assert_eq!(distinct_references.len(), population);
}

#[test]
fn token_rotation_leaves_owner_reference_invariant() {
    let scope = make_test_scope("https://api.github.com", "https://github.com", "octocat");
    let credential_initial = BoundCredential::new(
        scope.clone(),
        scope.instance().origin().clone(),
        AuthScheme::Bearer,
        ApiToken::new("fixture-token-initial-never-live").unwrap(),
    )
    .unwrap();
    let credential_rotated = BoundCredential::new(
        scope.clone(),
        scope.instance().origin().clone(),
        AuthScheme::Bearer,
        ApiToken::new("fixture-token-rotated-never-live").unwrap(),
    )
    .unwrap();
    let endpoint = scope.instance().origin().resolve(&["user"], &[]).unwrap();
    assert_ne!(
        credential_initial.authorize(&endpoint).unwrap().1,
        credential_rotated.authorize(&endpoint).unwrap().1,
    );
    let owner_initial = CredentialOwner::for_api(credential_initial.scope());
    let owner_rotated = CredentialOwner::for_api(credential_rotated.scope());

    assert_eq!(owner_initial.reference().unwrap(), owner_rotated.reference().unwrap());
}

#[test]
fn metadata_accessors_require_no_keyring_entry() {
    let scope = make_test_scope("https://api.github.com", "https://github.com", "octocat");
    let owner = CredentialOwner::for_api(&scope);

    // see NGG-226: metadata accessors expose service and account strings.
    let (service, account) = owner.tuple();
    assert_eq!(service, owner.service());
    assert_eq!(account, owner.account());

    assert_eq!(owner.reference().unwrap().len(), CREDENTIAL_OWNER_REFERENCE_LEN);
}

#[test]
fn pull_request_sync_cursor_checkpoint_accessor_contract() {
    let scope = make_test_scope("https://api.github.com", "https://github.com", "octocat");
    let repo_id = RemoteRepositoryId::new("repo_12345").unwrap();

    let first_cursor = PullRequestSyncCursor::first(&scope, &repo_id);
    assert_eq!(first_cursor.checkpoint(), None);
}
