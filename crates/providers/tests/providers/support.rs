use providers::contract::identity::{
    AccountId, AccountScope, Deployment, ProviderInstance, ProviderKind,
};
use providers::transport::origin::InstanceOrigin;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use providers::transport::{HttpTransport, ResponseFuture, TransportResult};
use reqwest::Request;
use serde_json::Value;

pub(super) struct ScriptedTransport {
    replies: Mutex<VecDeque<TransportResult>>,
    pub(super) requests: Mutex<Vec<Request>>,
}

impl ScriptedTransport {
    pub(super) fn new(replies: Vec<TransportResult>) -> Arc<Self> {
        Arc::new(Self { replies: Mutex::new(replies.into()), requests: Mutex::new(Vec::new()) })
    }

    pub(super) fn assert_exhausted(&self, expected_requests: usize) {
        let population = self.request_count();
        assert!(population >= 1);
        assert_eq!(population, expected_requests);
        self.assert_consumed();
    }

    pub(super) fn assert_consumed(&self) {
        assert!(self.replies.lock().unwrap().is_empty());
    }

    pub(super) fn assert_zero_requests(&self) {
        let requests = self.requests.lock().unwrap();
        let population = requests.len();
        assert_eq!(population, 0);
        assert_eq!(requests.len(), 0);
    }

    pub(super) fn request_count(&self) -> usize {
        self.requests.lock().unwrap().len()
    }

    pub(super) fn request_paths(&self) -> Vec<String> {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .map(|request| request.url().path().to_owned())
            .collect()
    }

    pub(super) fn urls(&self) -> Vec<String> {
        self.requests.lock().unwrap().iter().map(|request| request.url().to_string()).collect()
    }

    pub(super) fn bodies(&self) -> Vec<Value> {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .map(|request| {
                let bytes = request.body().and_then(|body| body.as_bytes()).unwrap();
                serde_json::from_slice(bytes).unwrap()
            })
            .collect()
    }

    pub(super) fn path_and_query(&self, index: usize) -> String {
        let requests = self.requests.lock().unwrap();
        let url = requests[index].url();
        format!("{}?{}", url.path(), url.query().unwrap_or_default())
    }

    pub(super) fn header(&self, index: usize, name: &str) -> Option<String> {
        self.requests.lock().unwrap()[index]
            .headers()
            .get(name)
            .map(|value| value.to_str().unwrap().to_owned())
    }

    pub(super) fn header_count(&self, index: usize, name: &str) -> usize {
        self.requests.lock().unwrap()[index].headers().get_all(name).iter().count()
    }
}

impl HttpTransport for ScriptedTransport {
    fn send(&self, request: Request) -> ResponseFuture<'_> {
        Box::pin(async move {
            self.requests.lock().unwrap().push(request);
            self.replies.lock().unwrap().pop_front().expect("unexpected provider request")
        })
    }
}

pub(super) fn client(
    scope: &providers::contract::identity::AccountScope,
    transport: Arc<dyn HttpTransport>,
    scheme: providers::contract::auth::AuthScheme,
    secret: &str,
) -> providers::transport::ApiClient {
    use providers::contract::auth::{ApiToken, BoundCredential};
    use providers::transport::{ApiClient, SpendCaller};
    let credential = BoundCredential::new(
        scope.clone(),
        scope.instance().origin().clone(),
        scheme,
        ApiToken::new(secret).unwrap(),
    )
    .unwrap();
    ApiClient::new(credential, transport, SpendCaller::ManualRefresh).unwrap()
}

pub(super) fn response(value: Value) -> TransportResult {
    Ok(providers::transport::HttpResponse {
        status: reqwest::StatusCode::OK,
        headers: reqwest::header::HeaderMap::new(),
        body: serde_json::to_vec(&value).unwrap(),
    })
}

pub(super) fn instance(kind: ProviderKind, deployment: Deployment) -> ProviderInstance {
    let (api, web) = match (kind, deployment) {
        (ProviderKind::GitHub, Deployment::Cloud) => {
            ("https://api.github.com", "https://github.com")
        }
        (ProviderKind::GitHub, Deployment::SelfHosted) => {
            ("https://enterprise.test:8443/api/v3", "https://enterprise.test:8443")
        }
        (ProviderKind::GitLab, Deployment::Cloud) => {
            ("https://gitlab.com/api/v4", "https://gitlab.com")
        }
        (ProviderKind::GitLab, Deployment::SelfHosted) => {
            ("https://gitlab.test:8443/forge/api/v4", "https://gitlab.test:8443/forge")
        }
        (ProviderKind::Forgejo, Deployment::Cloud) => {
            ("https://codeberg.org/api/v1", "https://codeberg.org")
        }
        (ProviderKind::Forgejo, Deployment::SelfHosted) => {
            ("https://forgejo.test:8443/forge/api/v1", "https://forgejo.test:8443/forge")
        }
    };
    ProviderInstance::new(
        kind,
        deployment,
        InstanceOrigin::parse(api).unwrap(),
        InstanceOrigin::parse(web).unwrap(),
    )
}

pub(super) fn cloud_scope(kind: ProviderKind, account: &str) -> AccountScope {
    AccountScope::new(instance(kind, Deployment::Cloud), AccountId::new(account).unwrap())
}
