use providers::transport::SpendCaller;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use git_engine::{AllowedCredentialKinds, GitCredential, RemoteIdentity, RemoteIntent};
use providers::{
    contract::{
        auth::{ApiToken, AuthScheme, BoundCredential},
        identity::{
            AccountId, AccountScope, Deployment, ProviderInstance, ProviderKind,
            RemoteRepositoryId, RepositoryIdentity, RepositoryLocator,
        },
    },
    review_repository::{CachedReviewRepository, ReviewRepositoryIdentity},
    transport::{ApiClient, HttpTransport, ResponseFuture, origin::InstanceOrigin},
};
use shared_errors::{Error, ReviewRepositoryRejection};

const TOKEN: &str = "secret-canary-review-token";

struct NoNetwork(AtomicUsize);

impl HttpTransport for NoNetwork {
    fn send(&self, _: reqwest::Request) -> ResponseFuture<'_> {
        self.0.fetch_add(1, Ordering::SeqCst);
        panic!("unexpected provider network call")
    }
}

fn scope(kind: ProviderKind, account: &str) -> AccountScope {
    let (api, web) = match kind {
        ProviderKind::GitHub => ("https://api.github.com", "https://github.com"),
        ProviderKind::GitLab => ("https://gitlab.com", "https://gitlab.com"),
        ProviderKind::Forgejo => ("https://codeberg.org/api/v1", "https://codeberg.org"),
    };
    AccountScope::new(
        ProviderInstance::new(
            kind,
            Deployment::Cloud,
            InstanceOrigin::parse(api).unwrap(),
            InstanceOrigin::parse(web).unwrap(),
        ),
        AccountId::new(account).unwrap(),
    )
}

fn fixture(kind: ProviderKind, path: &str) -> (CachedReviewRepository, RepositoryIdentity, String) {
    let account = scope(kind, "42");
    let host = account.instance().web_origin().host().to_owned();
    let ui = RepositoryIdentity::new(
        account.clone(),
        RemoteRepositoryId::new("123").unwrap(),
        RepositoryLocator::parse(path).unwrap(),
    );
    let web = format!("https://{host}/{path}");
    (
        CachedReviewRepository {
            scope: account,
            host,
            remote_id: "123".to_owned(),
            full_path: path.to_owned(),
        },
        ui,
        web,
    )
}

fn allowed() -> AllowedCredentialKinds {
    AllowedCredentialKinds {
        default_helper: false,
        username: false,
        ssh_agent: false,
        user_pass_plaintext: true,
    }
}

#[test]
fn review_keys_preserve_default_origins_and_isolate_nondefault_ports() {
    let mut keys = std::collections::BTreeSet::new();
    for (origin, expected_host) in [
        ("https://gitlab.com", "gitlab.com"),
        ("https://gitlab.com:443", "gitlab.com"),
        ("https://gitlab.com:8443", "gitlab.com_8443"),
        ("https://gitlab.com:9443", "gitlab.com_9443"),
    ] {
        let (mut cached, _, _) = fixture(ProviderKind::GitLab, "group/repo");
        cached.scope = AccountScope::new(
            ProviderInstance::new(
                ProviderKind::GitLab,
                Deployment::SelfHosted,
                InstanceOrigin::parse("https://api.gitlab.com:10443/api/v4").unwrap(),
                InstanceOrigin::parse(origin).unwrap(),
            ),
            AccountId::new("42").unwrap(),
        );
        let ui = RepositoryIdentity::new(
            cached.scope.clone(),
            RemoteRepositoryId::new(&cached.remote_id).unwrap(),
            RepositoryLocator::parse(&cached.full_path).unwrap(),
        );
        let web = cached.scope.instance().web_origin().resolve(&["group", "repo"], &[]).unwrap();
        let identity =
            ReviewRepositoryIdentity::derive(&cached, &cached.scope, &ui, web.as_str()).unwrap();
        assert_eq!(identity.key().host(), expected_host);
        assert_eq!(identity.key().remote_id(), "123");
        assert_eq!(identity.remote().host(), expected_host);
        assert_eq!(identity.remote().url(), format!("{web}.git"));
        assert_eq!(std::path::Path::new(identity.key().host()).components().count(), 1);
        assert_eq!(
            git_engine::ManagedReviewKey::parse(expected_host, "123").unwrap(),
            *identity.key()
        );
        keys.insert(identity.key().clone());
    }
    assert_eq!(keys.len(), 3);
    assert_eq!(
        git_engine::ManagedReviewKey::parse("gitlab.com", "123").unwrap(),
        git_engine::ManagedReviewKey::parse_with_port("gitlab.com", 443, "123").unwrap()
    );
    assert!(
        git_engine::ManagedReviewRemote::parse(
            "https://gitlab.com:8443/group/repo.git",
            "gitlab.com_9443"
        )
        .is_err()
    );
    assert!(
        git_engine::ManagedReviewRemote::parse(
            "https://gitlab.com_8443/group/repo.git",
            "gitlab.com_8443"
        )
        .is_err()
    );
    for host in [
        "gitlab.com_0",
        "gitlab.com_443",
        "gitlab.com_08443",
        "gitlab.com_65536",
        "gitlab.com_8443/escape",
    ] {
        assert!(git_engine::ManagedReviewKey::parse(host, "123").is_err());
    }
}

fn reason<T>(result: shared_errors::Result<T>) -> ReviewRepositoryRejection {
    match result {
        Err(Error::ReviewRepository { reason }) => reason,
        Err(error) => panic!("unexpected error: {error}"),
        Ok(_) => panic!("expected refusal"),
    }
}

fn client(account: &AccountScope) -> (ApiClient, Arc<NoNetwork>) {
    let transport = Arc::new(NoNetwork(AtomicUsize::new(0)));
    let credential = BoundCredential::new(
        account.clone(),
        account.instance().origin().clone(),
        AuthScheme::default_for(account.instance().kind()),
        ApiToken::new(TOKEN).unwrap(),
    )
    .unwrap();
    (ApiClient::new(credential, transport.clone(), SpendCaller::ManualRefresh).unwrap(), transport)
}

#[test]
fn hostile_host_and_remote_id_rejected_before_path_construction() {
    let mut refusals = Vec::new();
    for host in ["../escape", "127.0.0.1", "evil%2ecom", "GitHub.com", "github.com/escape"] {
        let (mut cached, ui, web) = fixture(ProviderKind::GitHub, "owner/repo");
        cached.host = host.to_owned();
        refusals.push(reason(ReviewRepositoryIdentity::derive(&cached, &cached.scope, &ui, &web)));
    }
    for id in ["../escape", "01", "-1", "1/2", "9999999999999999999999999"] {
        let (mut cached, ui, web) = fixture(ProviderKind::GitHub, "owner/repo");
        cached.remote_id = id.to_owned();
        refusals.push(reason(ReviewRepositoryIdentity::derive(&cached, &cached.scope, &ui, &web)));
    }
    for path in ["owner/repo\\evil", "owner/repo?query", "owner/repo#fragment", "owner/repo@evil"] {
        let (cached, ui, web) = fixture(ProviderKind::GitHub, path);
        refusals.push(reason(ReviewRepositoryIdentity::derive(&cached, &cached.scope, &ui, &web)));
    }
    assert!(refusals.len() >= 12);
    assert!(refusals.iter().all(|reason| matches!(
        reason,
        ReviewRepositoryRejection::InvalidHost
            | ReviewRepositoryRejection::InvalidRemoteId
            | ReviewRepositoryRejection::InvalidLocator
    )));
}

#[tokio::test]
async fn credential_source_refuses_different_account_origin_and_intent() {
    let (cached, ui, web) = fixture(ProviderKind::GitHub, "owner/repo");
    let identity = ReviewRepositoryIdentity::derive(&cached, &cached.scope, &ui, &web).unwrap();
    let (client, transport) = client(&cached.scope);
    let source = client.review_repository_credentials(&identity, "octocat").await.unwrap();
    let remote = RemoteIdentity::parse(identity.remote().url()).unwrap();
    let other_account = scope(ProviderKind::GitHub, "43");
    let wrong_origin = RemoteIdentity::parse("https://attacker.test/repo.git").unwrap();
    let wrong_port = RemoteIdentity::parse("https://github.com:8443/repo.git").unwrap();
    let mut no_password = allowed();
    no_password.user_pass_plaintext = false;
    let mut refusals = Vec::new();
    for (account, remote, intent, kinds, username) in [
        (&other_account, &remote, RemoteIntent::Fetch, allowed(), None),
        (&cached.scope, &wrong_origin, RemoteIntent::Fetch, allowed(), None),
        (&cached.scope, &wrong_port, RemoteIntent::Fetch, allowed(), None),
        (&cached.scope, &remote, RemoteIntent::Push, allowed(), None),
        (&cached.scope, &remote, RemoteIntent::Fetch, no_password, None),
        (&cached.scope, &remote, RemoteIntent::Fetch, allowed(), Some("wrong")),
    ] {
        refusals.push(reason(source.credential_for(account, remote, intent, kinds, username)));
    }
    assert!(refusals.len() >= 6);
    assert!(refusals.iter().all(|reason| matches!(
        reason,
        ReviewRepositoryRejection::IdentityMismatch
            | ReviewRepositoryRejection::OriginMismatch { .. }
            | ReviewRepositoryRejection::CredentialUnavailable
    )));
    assert!(
        matches!(source.credential_for(&cached.scope, &remote, RemoteIntent::Fetch, allowed(), None).unwrap(), GitCredential::UserPassPlaintext { username, .. } if username == "x-access-token")
    );
    assert_eq!(transport.0.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn credential_secret_never_enters_url_argv_log_or_error() {
    let mut artifacts = Vec::new();
    for (kind, path, username) in [
        (ProviderKind::GitHub, "owner/repo", "x-access-token"),
        (ProviderKind::GitLab, "group/repo", "account-login"),
    ] {
        let (cached, ui, web) = fixture(kind, path);
        let identity = ReviewRepositoryIdentity::derive(&cached, &cached.scope, &ui, &web).unwrap();
        let (client, transport) = client(&cached.scope);
        let source =
            client.review_repository_credentials(&identity, "account-login").await.unwrap();
        let remote = RemoteIdentity::parse(identity.remote().url()).unwrap();
        assert!(
            matches!(source.credential_for(&cached.scope, &remote, RemoteIntent::Fetch, allowed(), None).unwrap(), GitCredential::UserPassPlaintext { username: actual, .. } if actual == username)
        );
        let rejection = reason(source.credential_for(
            &cached.scope,
            &remote,
            RemoteIntent::Push,
            allowed(),
            None,
        ));
        artifacts.extend([
            identity.remote().url().to_owned(),
            format!("{rejection:?}"),
            rejection.to_string(),
            format!("{:?}", ApiToken::new(TOKEN).unwrap()),
        ]);
        assert_eq!(transport.0.load(Ordering::SeqCst), 0);
    }
    let (cached, ui, web) = fixture(ProviderKind::GitLab, "group/repo");
    let identity = ReviewRepositoryIdentity::derive(&cached, &cached.scope, &ui, &web).unwrap();
    let credential = BoundCredential::new(
        cached.scope.clone(),
        cached.scope.instance().origin().clone(),
        AuthScheme::Bearer,
        ApiToken::new(TOKEN).unwrap(),
    )
    .unwrap();
    let transport = Arc::new(NoNetwork(AtomicUsize::new(0)));
    let oauth_client =
        ApiClient::new(credential, transport.clone(), SpendCaller::ManualRefresh).unwrap();
    let oauth =
        oauth_client.review_repository_credentials(&identity, "account-login").await.unwrap();
    let remote = RemoteIdentity::parse(identity.remote().url()).unwrap();
    assert!(matches!(
        oauth.credential_for(&cached.scope, &remote, RemoteIntent::Fetch, allowed(), None).unwrap(),
        GitCredential::UserPassPlaintext { username, .. } if username == "oauth2"
    ));
    assert_eq!(transport.0.load(Ordering::SeqCst), 0);
    assert!(artifacts.len() >= 8);
    assert!(artifacts.iter().all(|artifact| !artifact.contains(TOKEN)));
    let implementation = include_str!("../src/review_repository.rs");
    assert!(!implementation.contains("std::process"));
    assert!(!implementation.contains("println!"));
    assert!(!implementation.contains("tracing::"));
}
