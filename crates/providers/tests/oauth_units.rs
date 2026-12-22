use providers::contract::auth::REDACTED;
use providers::contract::identity::ProviderKind;
use providers::oauth::code::{Callback, CallbackOutcome, MAX_CODE_BYTES, parse_callback};
use providers::oauth::config::{
    GITHUB_DEVICE_CODE_URL, GITHUB_REGISTERED_CLIENT_ID, GITHUB_TOKEN_URL, GITLAB_AUTHORIZE_URL,
    GITLAB_READ_ONLY_SCOPES, GITLAB_SCOPES, GITLAB_TOKEN_URL, MAX_CLIENT_ID_BYTES, scopes_for,
};
use providers::oauth::form::endpoint;
use providers::oauth::grant::{GrantedToken, provider_error_code};
use providers::oauth::pkce::{CHALLENGE_METHOD, PkcePair, base64url};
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
