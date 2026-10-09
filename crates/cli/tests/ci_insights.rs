use clap::{CommandFactory, Parser};
use gitvane_cli::commands::{Command, insights::InsightsCommand};
use gitvane_cli::{Cli, GlobalArgs};
use gitvane_core::provider_adapter::Adapter;
use gitvane_core::provider_service::{Connection, ProviderService};
use providers::contract::auth::{ApiToken, AuthScheme, BoundCredential};
use providers::contract::identity::{AccountId, AccountScope, Deployment, ProviderInstance};
use providers::github::GithubAdapter;
use providers::transport::origin::InstanceOrigin;
use providers::transport::{ApiClient, HttpTransport, ResponseFuture};
use reqwest::Request;
use shared_types::RemoteEntry;
use shared_types::provider::{
    ProviderAccount, ProviderDeployment, ProviderKind, ProviderProfile, ProviderTokenKind,
};
use std::sync::Arc;

const REMOTE_URL: &str = "git@github.com:owner/repository.git";
const FULL_PATH: &str = "owner/repository";
const CONNECTION_ID: &str = "github|https://api.github.com:443|fixture";

struct NoHttp;

impl HttpTransport for NoHttp {
    fn send(&self, _request: Request) -> ResponseFuture<'_> {
        Box::pin(async { panic!("remote link resolution must not use the provider network") })
    }
}

#[test]
fn ci_insights_json_command_parses() {
    let cli = Cli::try_parse_from(["gv", "insights", "ci", "--json"]).expect("parse");
    assert!(cli.global.json);
    assert_eq!(cli.command, Command::Insights { command: InsightsCommand::Ci { number: None } });
    let root = Cli::command();
    let insights = root.find_subcommand("insights").expect("insights");
    let ci = insights.find_subcommand("ci").expect("CI command");
    assert_eq!(ci.get_name(), "ci");
    assert!(ci.get_about().is_some());
}

#[tokio::test]
async fn absent_repository_returns_typed_unavailable_result() {
    let directory = tempfile::tempdir().expect("directory");
    let missing = directory.path().join("absent");
    let global = GlobalArgs { repo: Some(missing), json: true, ..GlobalArgs::default() };
    let output = gitvane_cli::commands::run(
        Command::Insights { command: InsightsCommand::Ci { number: None } },
        &global,
    )
    .await
    .expect("unavailable output");
    assert_eq!(output.command, "insights.ci");
    assert_eq!(output.result["kind"], "unavailable");
    assert_eq!(output.result["data"]["reason"], "repositoryUnavailable");
}

#[tokio::test]
async fn remote_session_remotes_resolve_connected_ci_repository() {
    let directory = tempfile::tempdir().expect("directory");
    let sql = Arc::new(store::open_app_sql_store(directory.path()).expect("SQL store"));
    let account_id = store::RecordId::generate().expect("account id");
    let account = store::ProviderAccountRecord {
        id: account_id.clone(),
        provider_kind: store::StoredProviderKind::GitHub,
        deployment: store::StoredDeployment::Cloud,
        host: store::ProviderHost::parse("github.com").expect("host"),
        origin: "https://github.com:443".to_owned(),
        remote_account_id: "fixture".to_owned(),
        credential_reference: store::CredentialReference::parse("keychain:fixture")
            .expect("credential reference"),
        login: Some("fixture".to_owned()),
    };
    sql.upsert_provider_account(account.clone()).await.expect("account stored");
    let cached = store::ProviderRepositoryRecord {
        id: store::RecordId::generate().expect("repository id"),
        provider_account_id: account_id.clone(),
        remote_repository_id: "42".to_owned(),
        display_name: "repository".to_owned(),
        full_path: FULL_PATH.to_owned(),
    };
    sql.upsert_provider_repository(cached.clone()).await.expect("repository stored");
    let profile = ProviderProfile {
        account: ProviderAccount {
            connection_id: CONNECTION_ID.to_owned(),
            kind: ProviderKind::GitHub,
            deployment: ProviderDeployment::Cloud,
            account_id: "fixture".to_owned(),
            login: "fixture".to_owned(),
            api_origin: "https://api.github.com:443".to_owned(),
            web_origin: "https://github.com:443".to_owned(),
            server_version: None,
        },
        token_kind: ProviderTokenKind::PersonalAccess,
        proxy: None,
        trusted_root_pem: None,
        oauth: None,
    };
    store::put_provider_profile(&sql, &profile).expect("profile stored");
    let api = InstanceOrigin::parse(&profile.account.api_origin).expect("API origin");
    let web = InstanceOrigin::parse(&profile.account.web_origin).expect("web origin");
    let instance = ProviderInstance::new(ProviderKind::GitHub, Deployment::Cloud, api.clone(), web);
    let scope = AccountScope::new(instance, AccountId::new("fixture").expect("account name"));
    let credential = BoundCredential::new(
        scope,
        api,
        AuthScheme::default_for(ProviderKind::GitHub),
        ApiToken::new("fixture-token").expect("token"),
    )
    .expect("credential");
    let adapter = Adapter::GitHub(
        GithubAdapter::new(ApiClient::new(credential, Arc::new(NoHttp)).expect("API client"))
            .expect("adapter"),
    );
    let service = ProviderService::new(Arc::clone(&sql), Arc::clone(&sql)).expect("service");
    service
        .install_test_connection(
            Arc::new(Connection::new(profile.account.clone(), adapter, true)),
            account_id,
        )
        .await;
    let remotes =
        vec![RemoteEntry { name: "origin".to_owned(), sanitized_url: REMOTE_URL.to_owned() }];
    assert_eq!(remotes.len(), 1);
    let linked = gitvane_cli::commands::insights::linked_remote_account(&sql, &service, &remotes)
        .await
        .expect("remote account")
        .expect("connected account");
    assert_eq!(linked.profile.account.connection_id, CONNECTION_ID);
    assert_eq!(linked.cached_repository(&sql).await.expect("cached repository"), cached);
}
