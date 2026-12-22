// see NGG-226: credential owner and deterministic reference tests.
use providers::contract::{
    auth::ApiToken,
    credential_owner::{
        API_KEYCHAIN_SERVICE, CREDENTIAL_OWNER_DOMAIN_TAG, CREDENTIAL_OWNER_HASH_HEX_LEN,
        CREDENTIAL_OWNER_PREFIX_LEN, CREDENTIAL_OWNER_REFERENCE_LEN,
        CREDENTIAL_OWNER_REFERENCE_PREFIX, CredentialOwner, CredentialOwnerKind,
        OAUTH_KEYCHAIN_SERVICE,
    },
    identity::{AccountId, AccountScope, Deployment, ProviderInstance, ProviderKind},
};
use providers::transport::origin::InstanceOrigin;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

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
