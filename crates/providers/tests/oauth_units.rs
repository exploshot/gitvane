use std::collections::BTreeSet;

use providers::contract::auth::REDACTED;
use providers::contract::identity::ProviderKind;
use providers::oauth::code::{Callback, CallbackOutcome, MAX_CODE_BYTES, parse_callback};
use providers::oauth::config::{
    GITHUB_CLIENT_ID_VARIABLE, GITHUB_DEVICE_CODE_URL, GITHUB_REDIRECT_URI,
    GITHUB_REGISTERED_CLIENT_ID, GITHUB_SCOPES, GITHUB_TOKEN_URL, GITLAB_AUTHORIZE_URL,
    GITLAB_CLIENT_ID_VARIABLE, GITLAB_READ_ONLY_SCOPES, GITLAB_REDIRECT_URI,
    GITLAB_REGISTERED_CLIENT_ID, GITLAB_SCOPES, GITLAB_TOKEN_URL, MAX_CLIENT_ID_BYTES,
    OAuthClientConfig, availability, client_id_variable, scopes_for,
};
use providers::oauth::form::{MAX_OAUTH_REQUEST_BYTES, encode_form, endpoint};
use providers::oauth::grant::{GrantedToken, MAX_SCOPE_COUNT, parse_scopes, provider_error_code};
use providers::oauth::pkce::{CHALLENGE_METHOD, PkcePair, base64url, random_secret};
use providers::oauth::secret::{
    ENVELOPE_VERSION, OAuthCredentialBinding, OAuthCredentialEnvelope, OAuthSecret,
};
use serde_json::json;
use sha2::{Digest, Sha256};
use shared_types::provider::{ProviderOAuthGrant, ProviderScopeProfile};

const ACCESS: &str = "fixture-access-never-live";
const REFRESH: &str = "fixture-refresh-never-live";
fn binding() -> OAuthCredentialBinding {
    OAuthCredentialBinding {
        scope_id: "github|https://api.github.com:443|42".into(),
        client_id: "fixture-client".into(),
        grant: ProviderOAuthGrant::DeviceCode,
    }
}

#[test]
fn github_requests_repository_user_organization_and_package_read_scopes() {
    let full = scopes_for(ProviderKind::GitHub, ProviderScopeProfile::Full);
    let read_only = scopes_for(ProviderKind::GitHub, ProviderScopeProfile::ReadOnly);
    assert_eq!(full.len(), GITHUB_SCOPES.len());
    assert_eq!(
        full,
        vec![
            "repo".to_owned(),
            "read:user".to_owned(),
            "read:org".to_owned(),
            "read:packages".to_owned()
        ]
    );
    assert_eq!(read_only, full);
}

#[test]
fn gitlab_read_only_profile_drops_write_scope() {
    let full = scopes_for(ProviderKind::GitLab, ProviderScopeProfile::Full);
    let read_only = scopes_for(ProviderKind::GitLab, ProviderScopeProfile::ReadOnly);
    assert_eq!(full.len(), GITLAB_SCOPES.len());
    assert_eq!(read_only.len(), GITLAB_READ_ONLY_SCOPES.len());
    assert!(!full.is_empty() && !read_only.is_empty());
    assert_eq!(full, vec!["api".to_owned()]);
    assert_eq!(read_only, vec!["read_api".to_owned()]);
    assert_ne!(full, read_only);
}

#[test]
fn availability_describes_both_providers() {
    let report = availability();
    assert_eq!(report.providers.len(), 2);
    let github = report
        .providers
        .iter()
        .find(|entry| entry.kind == shared_types::provider::ProviderKind::GitHub)
        .expect("github availability");
    let gitlab = report
        .providers
        .iter()
        .find(|entry| entry.kind == shared_types::provider::ProviderKind::GitLab)
        .expect("gitlab availability");
    assert_eq!(github.client_id_variable, GITHUB_CLIENT_ID_VARIABLE);
    assert_eq!(gitlab.client_id_variable, GITLAB_CLIENT_ID_VARIABLE);
    assert_eq!(github.grant, ProviderOAuthGrant::DeviceCode);
    assert_eq!(gitlab.grant, ProviderOAuthGrant::AuthorizationCodePkce);
    assert!(!github.scopes.is_empty() && !gitlab.scopes.is_empty());
    assert_eq!(gitlab.read_only_scopes, vec!["read_api".to_owned()]);
    assert!(github.configured && gitlab.configured);
    assert!(github.configuration_error.is_none() && gitlab.configuration_error.is_none());
}

#[test]
fn shared_provider_kinds_identify_oauth_clients() {
    let providers = availability().providers;
    assert_eq!(providers.len(), 2);
    let kinds: BTreeSet<_> = providers.iter().map(|provider| provider.kind).collect();
    assert_eq!(kinds, BTreeSet::from([ProviderKind::GitHub, ProviderKind::GitLab]));
    for provider in providers {
        assert!(!client_id_variable(provider.kind).is_empty());
    }
}

#[test]
fn provider_identity_uses_shared_provider_types() {
    fn shared_kind(kind: shared_types::provider::ProviderKind) -> &'static str {
        kind.label()
    }

    fn shared_deployment(deployment: shared_types::provider::ProviderDeployment) -> bool {
        deployment == shared_types::provider::ProviderDeployment::Cloud
    }

    assert_eq!(shared_kind(ProviderKind::GitHub), "github");
    assert_eq!(ProviderKind::GitLab.to_string(), "gitlab");
    assert!(shared_deployment(providers::contract::identity::Deployment::Cloud));
}

#[test]
fn client_identifier_validation_rejects_malformed_values() {
    let long = "a".repeat(MAX_CLIENT_ID_BYTES + 1);
    let rejected = ["", "   ", "client id", "client\tid", "client\u{200b}id", long.as_str()];
    assert_eq!(rejected.len(), 6);
    for raw in rejected {
        assert!(
            OAuthClientConfig::new(ProviderKind::GitHub, raw).is_err(),
            "client identifier accepted: {raw:?}"
        );
    }
    let config = OAuthClientConfig::new(ProviderKind::GitLab, "  Iv1.fixture-client  ")
        .expect("trimmed client identifier");
    assert_eq!(config.client_id(), "Iv1.fixture-client");
    assert_eq!(config.grant(), ProviderOAuthGrant::AuthorizationCodePkce);
    assert_eq!(config.kind(), ProviderKind::GitLab);
}

#[test]
fn endpoints_are_pinned_to_provider_https_origins() {
    let accepted = [
        (GITHUB_DEVICE_CODE_URL, ProviderKind::GitHub),
        (GITHUB_TOKEN_URL, ProviderKind::GitHub),
        (GITLAB_AUTHORIZE_URL, ProviderKind::GitLab),
        (GITLAB_TOKEN_URL, ProviderKind::GitLab),
    ];
    assert_eq!(accepted.len(), 4);
    for (raw, kind) in accepted {
        let url = endpoint(raw, kind).expect("pinned endpoint");
        assert_eq!(url.scheme(), "https");
    }
    let rejected = [
        ("http://github.com/login/device/code", ProviderKind::GitHub),
        ("https://github.com.evil.test/login/device/code", ProviderKind::GitHub),
        ("https://gitlab.com/oauth/token", ProviderKind::GitHub),
        ("https://github.com/login/device/code", ProviderKind::GitLab),
        ("https://user:secret@github.com/login/device/code", ProviderKind::GitHub),
        ("https://github.com/login/device/code?next=1", ProviderKind::GitHub),
        ("https://github.com/login/device/code#fragment", ProviderKind::GitHub),
        ("https://github.com:8443/login/device/code", ProviderKind::GitHub),
    ];
    assert_eq!(rejected.len(), 8);
    for (raw, kind) in rejected {
        assert!(endpoint(raw, kind).is_err(), "endpoint accepted: {raw}");
    }
}

#[test]
fn form_encoding_is_bounded_and_escaped() {
    let body = encode_form(&[("client_id", "Iv1.fixture"), ("scope", "repo read:user")])
        .expect("encoded form");
    assert!(body.contains("client_id=Iv1.fixture"));
    assert!(body.contains("scope=repo+read%3Auser"));
    assert!(body.len() <= MAX_OAUTH_REQUEST_BYTES);
    assert!(encode_form(&[]).is_err());
    let oversized = "x".repeat(MAX_OAUTH_REQUEST_BYTES);
    assert!(encode_form(&[("code", oversized.as_str())]).is_err());
}

#[test]
fn callback_accepts_only_the_registered_native_scheme() {
    let outcome = parse_callback("dev.gitvane.app://oauth/gitlab?state=abc&code=xyz")
        .expect("native callback");
    assert_eq!(
        outcome,
        CallbackOutcome::Authorized(Callback {
            kind: ProviderKind::GitLab,
            state: "abc".to_owned(),
            code: "xyz".to_owned()
        })
    );
    let denied = parse_callback("dev.gitvane.app://oauth/gitlab?state=abc&error=access_denied")
        .expect("denied callback");
    assert_eq!(
        denied,
        CallbackOutcome::Denied { kind: ProviderKind::GitLab, state: "abc".to_owned() }
    );
}

#[test]
fn github_callback_path_is_recognized_and_carries_the_github_kind() {
    let outcome = parse_callback("dev.gitvane.app://oauth/github?state=abc&code=xyz")
        .expect("native github callback");
    assert_eq!(
        outcome,
        CallbackOutcome::Authorized(Callback {
            kind: ProviderKind::GitHub,
            state: "abc".to_owned(),
            code: "xyz".to_owned()
        })
    );
    let denied = parse_callback("dev.gitvane.app://oauth/github?state=abc&error=access_denied")
        .expect("denied github callback");
    assert_eq!(
        denied,
        CallbackOutcome::Denied { kind: ProviderKind::GitHub, state: "abc".to_owned() }
    );
}

#[test]
fn callback_rejects_foreign_duplicate_and_credential_bearing_urls() {
    let long_state = "a".repeat(MAX_CODE_BYTES + 1);
    let oversized = format!("dev.gitvane.app://oauth/gitlab?state={long_state}&code=xyz");
    let rejected = [
        "",
        "not-a-url",
        "https://gitvane.dev/oauth/gitlab?state=abc&code=xyz",
        "dev.gitvane.app://oauth/bitbucket?state=abc&code=xyz",
        "dev.gitvane.app://callback/gitlab?state=abc&code=xyz",
        "dev.gitvane.app://callback/github?state=abc&code=xyz",
        "dev.gitvane.app://oauth/gitlab?code=xyz",
        "dev.gitvane.app://oauth/gitlab?state=abc",
        "dev.gitvane.app://oauth/gitlab?state=abc&code=xyz#token=leak",
        "dev.gitvane.app://oauth/gitlab?state=abc&code=xyz&error=access_denied",
        "dev.gitvane.app://oauth/gitlab?state=abc&error=server_error",
        "dev.gitvane.app://oauth/gitlab?state=&code=xyz",
        "dev.gitvane.app://oauth/gitlab?state=abc&code=",
        "dev.gitvane.app://oauth/gitlab?state=a b&code=xyz",
        "dev.gitvane.app://oauth/gitlab?state=a&state=b&code=xyz",
        "dev.gitvane.app://oauth/github?code=xyz",
        "dev.gitvane.app://oauth/github?state=abc",
        oversized.as_str(),
    ];
    assert_eq!(rejected.len(), 18);
    for raw in rejected {
        assert!(parse_callback(raw).is_err(), "callback accepted: {raw}");
    }
}

#[test]
fn redirect_uri_matches_the_bundle_identifier() {
    assert_eq!(GITLAB_REDIRECT_URI, "dev.gitvane.app://oauth/gitlab");
    let outcome = parse_callback(&format!("{GITLAB_REDIRECT_URI}?state=abc&code=xyz"));
    assert!(outcome.is_ok());
}

#[test]
fn github_redirect_uri_matches_the_registered_callback_path() {
    assert_eq!(GITHUB_REDIRECT_URI, "dev.gitvane.app://oauth/github");
    let outcome = parse_callback(&format!("{GITHUB_REDIRECT_URI}?state=abc&code=xyz"));
    assert!(outcome.is_ok());
}

#[test]
fn pkce_challenge_is_the_s256_digest_of_the_verifier() {
    assert_eq!(CHALLENGE_METHOD, "S256");
    let pair = PkcePair::generate().expect("pkce pair");
    let expected = base64url(Sha256::digest(pair.verifier().expose().as_bytes()).as_slice());
    assert_eq!(pair.challenge(), expected);
    assert!(pair.verifier().expose().len() >= 43);
    let other = PkcePair::generate().expect("second pkce pair");
    assert_ne!(pair.verifier().expose(), other.verifier().expose());
    assert_ne!(pair.challenge(), other.challenge());
}

#[test]
fn random_secrets_are_unique_and_url_safe() {
    let mut seen: Vec<String> = Vec::new();
    for _ in 0..16 {
        let secret = random_secret().expect("random secret");
        let value = secret.expose().to_owned();
        assert!(value.chars().all(|character| character.is_ascii_alphanumeric()
            || character == '-'
            || character == '_'));
        assert!(!seen.contains(&value));
        seen.push(value);
    }
    assert_eq!(seen.len(), 16);
}

#[test]
fn granted_token_parses_scopes_expiry_and_refresh() {
    let token = GrantedToken::parse(&json!({
        "access_token": ACCESS,
        "refresh_token": REFRESH,
        "expires_in": 7200,
        "scope": "api,read_api"
    }))
    .expect("granted token");
    assert_eq!(token.scopes.len(), 2);
    assert_eq!(token.expires_in_seconds, Some(7200));
    assert!(token.refresh.is_some());
    assert!(token.grants(&["api".to_owned()]));
    assert!(!token.grants(&["write_repository".to_owned()]));

    let bare = GrantedToken::parse(&json!({ "access_token": ACCESS })).expect("bare token");
    assert!(bare.refresh.is_none());
    assert_eq!(bare.expires_in_seconds, None);
    assert!(bare.scopes.is_empty());
    assert!(bare.grants(&[]));
}

#[test]
fn granted_token_rejects_malformed_payloads() {
    let rejected = [
        json!({}),
        json!({ "access_token": "" }),
        json!({ "access_token": ACCESS, "expires_in": 0 }),
        json!({ "access_token": ACCESS, "expires_in": "later" }),
        json!({ "access_token": ACCESS, "refresh_token": 7 }),
        json!({ "access_token": ACCESS, "scope": 7 }),
        json!({ "access_token": ACCESS, "scope": "a b\u{7f}" }),
    ];
    assert_eq!(rejected.len(), 7);
    for value in &rejected {
        assert!(GrantedToken::parse(value).is_err(), "token accepted: {value}");
    }
}

#[test]
fn scope_parsing_is_deduplicated_and_bounded() {
    let scopes = parse_scopes("repo repo read:user").expect("scopes");
    assert_eq!(scopes.len(), 2);
    let overflow = (0..=MAX_SCOPE_COUNT).map(|index| format!("s{index}")).collect::<Vec<_>>();
    assert!(overflow.len() > MAX_SCOPE_COUNT);
    assert!(parse_scopes(&overflow.join(" ")).is_err());
    assert_eq!(provider_error_code(&json!({ "error": "slow_down" })), Some("slow_down"));
    assert_eq!(provider_error_code(&json!({ "access_token": ACCESS })), None);
}

#[test]
fn scope_parsing_rejects_large_unique_scope_payloads() {
    const UNIQUE_SCOPE_COUNT: usize = 10_000;
    const MAX_PROVIDER_RESPONSE_BYTES: usize = 64 * 1024;

    let raw =
        (0..UNIQUE_SCOPE_COUNT).map(|index| format!("s{index}")).collect::<Vec<_>>().join(" ");
    assert_eq!(raw.split(' ').count(), UNIQUE_SCOPE_COUNT);
    assert!(raw.len() <= MAX_PROVIDER_RESPONSE_BYTES);
    const { assert!(UNIQUE_SCOPE_COUNT > MAX_SCOPE_COUNT) };
    assert!(parse_scopes(&raw).is_err());
}

#[test]
fn secrets_never_render_their_value() {
    let secret = OAuthSecret::new(ACCESS).expect("secret");
    assert_eq!(format!("{secret:?}"), REDACTED);
    assert_eq!(format!("{secret}"), REDACTED);
    assert!(!format!("{secret:?}").contains(ACCESS));
    let envelope = OAuthCredentialEnvelope::new(
        OAuthSecret::new(ACCESS).expect("access"),
        Some(OAuthSecret::new(REFRESH).expect("refresh")),
        1_700_000_000,
        Some(1_700_007_200),
        binding(),
    );
    let rendered = format!("{envelope:?}");
    assert_eq!(rendered, REDACTED);
    assert!(!rendered.contains(ACCESS) && !rendered.contains(REFRESH));
}

#[test]
fn secret_validation_rejects_whitespace_and_control_bytes() {
    let rejected = ["", " ", "with space", "with\ttab", "with\nnewline", "caf\u{e9}"];
    assert_eq!(rejected.len(), 6);
    for raw in rejected {
        assert!(OAuthSecret::new(raw).is_err(), "secret accepted: {raw:?}");
    }
}

#[test]
fn credential_envelope_round_trips_and_pins_its_version() {
    let envelope = OAuthCredentialEnvelope::new(
        OAuthSecret::new(ACCESS).expect("access"),
        Some(OAuthSecret::new(REFRESH).expect("refresh")),
        1_700_000_000,
        Some(1_700_007_200),
        binding(),
    );
    let bytes = envelope.encode().expect("encoded envelope");
    let decoded = OAuthCredentialEnvelope::decode(&bytes).expect("decoded envelope");
    assert_eq!(decoded, envelope);
    assert_eq!(decoded.obtained_at(), 1_700_000_000);
    assert_eq!(decoded.access().expose(), ACCESS);
    assert_eq!(decoded.refresh().map(OAuthSecret::expose), Some(REFRESH));
    assert_eq!(decoded.expires_at(), Some(1_700_007_200));
    assert_eq!(decoded.binding(), &binding());
    let wire: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert!(!wire.as_object().unwrap().is_empty());
    assert!(!wire.as_object().unwrap().contains_key("verifier"));

    let mut foreign_version = wire.clone();
    foreign_version["version"] = json!(ENVELOPE_VERSION + 1);
    let foreign = serde_json::to_vec(&foreign_version).expect("foreign envelope");
    assert!(OAuthCredentialEnvelope::decode(&foreign).is_err());
    assert!(OAuthCredentialEnvelope::decode(&[]).is_err());
    assert!(OAuthCredentialEnvelope::decode(b"{").is_err());
}

#[test]
fn malformed_runtime_client_configuration_never_falls_back_to_a_build_identifier() {
    use providers::oauth::config::resolve_client_id;
    let absent = resolve_client_id(
        ProviderKind::GitHub,
        Err(std::env::VarError::NotPresent),
        Some("build-client"),
    )
    .unwrap();
    assert_eq!(absent.client_id(), "build-client");
    let long_client_id = "x".repeat(MAX_CLIENT_ID_BYTES + 1);
    let values = ["bad client".to_owned(), long_client_id, String::new(), "   ".to_owned()];
    assert_eq!(values.len(), 4);
    for value in values {
        assert!(resolve_client_id(ProviderKind::GitHub, Ok(value), Some("build-client")).is_err());
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        let invalid = std::ffi::OsString::from_vec(vec![0xff]);
        assert!(
            resolve_client_id(
                ProviderKind::GitHub,
                Err(std::env::VarError::NotUnicode(invalid)),
                Some("build-client")
            )
            .is_err()
        );
    }
}

#[test]
fn client_id_resolution_order_is_runtime_then_build_then_default() {
    use providers::oauth::config::resolve_client_id;
    let runtime_wins = resolve_client_id(
        ProviderKind::GitHub,
        Ok("runtime-client".to_owned()),
        Some("build-client"),
    )
    .unwrap();
    assert_eq!(runtime_wins.client_id(), "runtime-client");

    let build_wins = resolve_client_id(
        ProviderKind::GitHub,
        Err(std::env::VarError::NotPresent),
        Some("build-client"),
    )
    .unwrap();
    assert_eq!(build_wins.client_id(), "build-client");

    let default_wins =
        resolve_client_id(ProviderKind::GitHub, Err(std::env::VarError::NotPresent), None).unwrap();
    assert_eq!(default_wins.client_id(), GITHUB_REGISTERED_CLIENT_ID);
}

#[test]
fn blank_runtime_value_is_rejected_even_with_a_present_build_value() {
    use providers::oauth::config::resolve_client_id;
    let blank_runtime_present_build =
        resolve_client_id(ProviderKind::GitHub, Ok(String::new()), Some("build-client"));
    assert!(blank_runtime_present_build.is_err());

    let whitespace_runtime_present_build =
        resolve_client_id(ProviderKind::GitHub, Ok("   ".to_owned()), Some("build-client"));
    assert!(whitespace_runtime_present_build.is_err());
}

#[test]
fn blank_build_value_falls_through_to_the_registered_default_when_runtime_is_absent() {
    use providers::oauth::config::resolve_client_id;
    let absent_runtime_empty_build =
        resolve_client_id(ProviderKind::GitHub, Err(std::env::VarError::NotPresent), Some(""))
            .unwrap();
    assert_eq!(absent_runtime_empty_build.client_id(), GITHUB_REGISTERED_CLIENT_ID);

    let absent_runtime_whitespace_build =
        resolve_client_id(ProviderKind::GitHub, Err(std::env::VarError::NotPresent), Some("   "))
            .unwrap();
    assert_eq!(absent_runtime_whitespace_build.client_id(), GITHUB_REGISTERED_CLIENT_ID);
}

#[test]
fn registered_github_default_matches_the_ngg_200_oauth_app_registration() {
    assert_eq!(GITHUB_REGISTERED_CLIENT_ID, "Ov23li2yX3NP5zLS3onW");
}

#[test]
fn gitlab_client_id_resolution_order_is_runtime_then_build_then_default() {
    use providers::oauth::config::resolve_client_id;
    let runtime_wins = resolve_client_id(
        ProviderKind::GitLab,
        Ok("runtime-client".to_owned()),
        Some("build-client"),
    )
    .unwrap();
    assert_eq!(runtime_wins.client_id(), "runtime-client");

    let build_wins = resolve_client_id(
        ProviderKind::GitLab,
        Err(std::env::VarError::NotPresent),
        Some("build-client"),
    )
    .unwrap();
    assert_eq!(build_wins.client_id(), "build-client");

    let default_wins =
        resolve_client_id(ProviderKind::GitLab, Err(std::env::VarError::NotPresent), None).unwrap();
    assert_eq!(default_wins.client_id(), GITLAB_REGISTERED_CLIENT_ID);
}

#[test]
fn gitlab_blank_build_value_falls_through_to_the_registered_default_when_runtime_is_absent() {
    use providers::oauth::config::resolve_client_id;
    let absent_runtime_empty_build =
        resolve_client_id(ProviderKind::GitLab, Err(std::env::VarError::NotPresent), Some(""))
            .unwrap();
    assert_eq!(absent_runtime_empty_build.client_id(), GITLAB_REGISTERED_CLIENT_ID);

    let absent_runtime_whitespace_build =
        resolve_client_id(ProviderKind::GitLab, Err(std::env::VarError::NotPresent), Some("   "))
            .unwrap();
    assert_eq!(absent_runtime_whitespace_build.client_id(), GITLAB_REGISTERED_CLIENT_ID);
}

#[test]
fn registered_gitlab_default_matches_the_ngg_200_oauth_app_registration() {
    assert_eq!(
        GITLAB_REGISTERED_CLIENT_ID,
        "c41085f0d8ce283bd83d9420b4ffb08ba953383578e6d3e6aef30b654ab7c9bc"
    );
}

struct StatusTransport(reqwest::StatusCode, serde_json::Value);
impl providers::transport::HttpTransport for StatusTransport {
    fn send(&self, _: reqwest::Request) -> providers::transport::ResponseFuture<'_> {
        Box::pin(async move {
            Ok(providers::transport::HttpResponse {
                status: self.0,
                headers: reqwest::header::HeaderMap::new(),
                body: serde_json::to_vec(&self.1).unwrap(),
            })
        })
    }
}

#[tokio::test]
async fn non_success_http_status_cannot_grant_tokens_but_preserves_protocol_errors() {
    use providers::oauth::form::post_form;
    use providers::transport::HttpTransport;
    use std::sync::Arc;
    let cases = [
        reqwest::StatusCode::BAD_REQUEST,
        reqwest::StatusCode::FOUND,
        reqwest::StatusCode::UNAUTHORIZED,
    ];
    assert_eq!(cases.len(), 3);
    for status in cases {
        let transport: Arc<dyn HttpTransport> =
            Arc::new(StatusTransport(status, json!({ "access_token": ACCESS, "scope": "repo" })));
        assert!(
            post_form(
                &transport,
                reqwest::Url::parse(GITHUB_TOKEN_URL).unwrap(),
                &[("client_id", "fixture")],
                "GitHub"
            )
            .await
            .is_err()
        );
    }
    let transport: Arc<dyn HttpTransport> = Arc::new(StatusTransport(
        reqwest::StatusCode::BAD_REQUEST,
        json!({ "error": "invalid_grant" }),
    ));
    let error = post_form(
        &transport,
        reqwest::Url::parse(GITLAB_TOKEN_URL).unwrap(),
        &[("client_id", "fixture")],
        "GitLab",
    )
    .await
    .unwrap();
    assert_eq!(provider_error_code(&error), Some("invalid_grant"));
}
