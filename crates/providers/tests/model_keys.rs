use std::collections::VecDeque;
use std::net::IpAddr;
use std::sync::{Arc, Mutex};

use providers::egress::{
    EgressBody, EgressRequest, HttpFuture, HttpResponse, HttpTransport, PinnedDestination, Resolver,
};
use providers::model_keys::{ConfiguredModel, ModelKeyCheck, ModelSecret, check_model_key};
use reqwest::header::{HeaderName, HeaderValue};
use shared_errors::{Error, ModelKeyRefusal, Result};
use shared_types::account_registry::{
    AccountCredentialReference, AccountToolKind, OPENROUTER_SERVICE_URL,
};

const PUBLIC_ADDRESS: &str = "8.8.8.8";
const HANDLE: &str = "keychain:model-key-test";
const MODEL: &str = "vendor/coder";
const CLAUDE_MODELS: &str = r#"{"data":[{"id":"claude-test"}]}"#;
const ROUTER_MODELS: &str =
    r#"{"data":[{"id":"vendor/coder","name":"Coder","supported_parameters":["temperature"]}]}"#;

struct PublicResolver;

impl Resolver for PublicResolver {
    fn resolve(&self, _host: &str) -> Result<Vec<IpAddr>> {
        Ok(vec![PUBLIC_ADDRESS.parse().expect("address")])
    }

    fn duplicate(&self) -> Arc<dyn Resolver + Send + Sync> {
        Arc::new(Self)
    }
}

struct ScriptedService {
    replies: Mutex<VecDeque<(u16, &'static str)>>,
}

impl HttpTransport for ScriptedService {
    fn exchange<'a>(
        &'a self,
        _destination: &'a PinnedDestination,
        _request: &'a EgressRequest,
        _body: &'a [u8],
        authorization: Option<(HeaderName, HeaderValue)>,
    ) -> HttpFuture<'a> {
        assert!(authorization.is_some());
        let (status, body) =
            self.replies.lock().expect("replies").pop_front().expect("scripted reply");
        Box::pin(async move {
            Ok(HttpResponse {
                status,
                location: None,
                body: EgressBody::Complete(body.as_bytes().to_vec()),
            })
        })
    }
}

async fn check(
    credential: &AccountCredentialReference,
    tool: AccountToolKind,
    replies: &[(u16, &'static str)],
) -> std::result::Result<ModelKeyCheck, ModelKeyRefusal> {
    let service = ScriptedService { replies: Mutex::new(replies.iter().copied().collect()) };
    let secret = ModelSecret::new(b"controlled-test-secret".to_vec()).expect("secret");
    let outcome = check_model_key(credential, tool, secret, &PublicResolver, &service).await;
    assert!(service.replies.lock().expect("replies").is_empty());
    outcome.map_err(|error| match error {
        Error::ModelKeyRefused { reason } => reason,
        other => panic!("untyped refusal: {other}"),
    })
}

#[tokio::test]
async fn a_key_test_tells_wrong_key_no_credit_and_missing_tools_apart() {
    let claude = AccountCredentialReference::ApiKey { handle: HANDLE.to_owned() };
    let refused = [
        (vec![(401, "")], ModelKeyRefusal::InvalidKey),
        (vec![(429, "")], ModelKeyRefusal::RateLimited),
        (vec![(503, "")], ModelKeyRefusal::Unreachable),
        (vec![(200, "<html>")], ModelKeyRefusal::NotCompatible),
        (vec![(200, CLAUDE_MODELS), (400, "")], ModelKeyRefusal::NoCredit),
        (vec![(200, CLAUDE_MODELS), (402, "")], ModelKeyRefusal::NoCredit),
    ];
    assert_eq!(refused.len(), 6);
    for (replies, reason) in refused {
        assert_eq!(check(&claude, AccountToolKind::ClaudeCode, &replies).await, Err(reason));
    }
    let router = AccountCredentialReference::OpenAiCompatible {
        handle: HANDLE.to_owned(),
        url: OPENROUTER_SERVICE_URL.to_owned(),
        model: MODEL.to_owned(),
    };
    let spent = [(200, r#"{"data":{"limit_remaining":0}}"#)];
    assert_eq!(
        check(&router, AccountToolKind::Codex, &spent).await,
        Err(ModelKeyRefusal::NoCredit)
    );
    let usable = [(200, r#"{"data":{"limit_remaining":7.32}}"#), (200, ROUTER_MODELS)];
    assert_eq!(
        check(&router, AccountToolKind::Codex, &usable).await,
        Ok(ModelKeyCheck {
            models: 1,
            configured_model: ConfiguredModel::WithoutTools,
            credit_remaining: Some(7.32),
        })
    );
    let gemini = AccountCredentialReference::ApiKey { handle: HANDLE.to_owned() };
    let listed = [(200, r#"{"models":[{"name":"models/gemini-test"}]}"#)];
    assert_eq!(
        check(&gemini, AccountToolKind::Antigravity, &listed).await,
        Ok(ModelKeyCheck {
            models: 1,
            configured_model: ConfiguredModel::NotChecked,
            credit_remaining: None,
        })
    );
    assert_eq!(
        check(&gemini, AccountToolKind::Antigravity, &[(400, "")]).await,
        Err(ModelKeyRefusal::InvalidKey)
    );
}
