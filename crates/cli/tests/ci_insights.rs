use clap::{CommandFactory, Parser};
use gitvane_cli::commands::{Command, insights::InsightsCommand};
use gitvane_cli::reply::EXIT_INVALID_INPUT;
use gitvane_cli::{Cli, GlobalArgs};
use gitvane_core::provider_adapter::Adapter;
use gitvane_core::provider_service::{Connection, ProviderService};
use providers::contract::auth::{ApiToken, AuthScheme, BoundCredential};
use providers::contract::identity::{AccountId, AccountScope, Deployment, ProviderInstance};
use providers::github::GithubAdapter;
use providers::transport::origin::InstanceOrigin;
use providers::transport::{ApiClient, HttpTransport, ResponseFuture, SpendCaller};
use providers_remote::{AuthSecret, Cancellation, ReadHandler, RemoteServer, TransportLimits};
use reqwest::Request;
use shared_errors::{Error, Result};
use shared_types::provider::{
    ProviderAccount, ProviderDeployment, ProviderKind, ProviderProfile, ProviderTokenKind,
};
use shared_types::remote_catalog::{CatalogMethod, GrantedRepository, RepositoryGrants};
use shared_types::remote_protocol::{
    JsonRpcVersion, ProtocolText, REMOTE_PROTOCOL_VERSION, RemoteGrantId, RemoteIncarnationId,
    RemoteSessionId, RpcRequest, ServerWelcome,
};
use shared_types::{CiInsights, CiInsightsUnavailableReason, HistoryIndexStatus, RemoteEntry};
use std::os::unix::fs::PermissionsExt;
use std::process::Command as Process;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::net::UnixListener;
use tokio::sync::Notify;
use workspace_runtime::reads::{ReadOperation, ReadResult};
use workspace_runtime::repository_operation::{RepositoryOperation, RepositoryResult};

const REMOTE_URL: &str = "git@github.com:owner/repository.git";
const FULL_PATH: &str = "owner/repository";
const CONNECTION_ID: &str = "github|https://api.github.com:443|12345";
const REMOTE_ACCOUNT_ID: &str = "12345";
const REMOTE_GRANT: &str = "ci-insights-grant";
const REMOTE_HOST_GRANT: &str = "ci-insights-host-grant";
const REMOTE_LABEL: &str = "CI fixture";
const REMOTE_PATH: &str = "/srv/ci-repository";
const REMOTE_TOKEN: [u8; 32] = [73; 32];
const REMOTE_RUNTIME_MODE: u32 = 0o700;
const REMOTE_READ_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);
const INVALID_REMOTE_TOKEN: &[u8] = b"invalid token";
const INVALID_REMOTE_GRANT: &str = "missing-grant";
const INDEX_SNAPSHOT: &str = "insights-index-snapshot";
const INDEXED_COUNT: u64 = 1;

#[derive(Clone, Copy)]
pub(super) enum InterruptedRead {
    First,
    Progress,
    Activity,
    Hotspots,
    Coupling,
}

fn assert_invalid_app_data_directory(command: &[&str]) {
    let fixture = crate::common::repository();
    let output = Process::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--repo")
        .arg(&fixture.path)
        .arg("--json")
        .args(command)
        .env(workspace_runtime::app_data::DATA_DIR_ENV_VAR, "")
        .output()
        .expect("gv output");
    assert_eq!(output.status.code(), Some(i32::from(EXIT_INVALID_INPUT)));
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).expect("gv reply");
    assert_eq!(reply["code"], "validation");
    assert_eq!(reply["class"], "invalid_input");
    assert!(reply.get("result").is_none());
}

struct RemoteInsightsHost {
    reads: Arc<AtomicUsize>,
    interrupt: Option<(Arc<Notify>, InterruptedRead)>,
    repository_missing: bool,
}

impl ReadHandler for RemoteInsightsHost {
    type Operation = RepositoryOperation;
    type Output = RepositoryResult;

    fn session_opened(&self, _: &ServerWelcome) -> Result<()> {
        Ok(())
    }

    fn repository_grants(&self, welcome: &ServerWelcome) -> Result<Option<RepositoryGrants>> {
        Ok(Some(RepositoryGrants {
            jsonrpc: JsonRpcVersion::V2,
            protocol_version: REMOTE_PROTOCOL_VERSION,
            method: CatalogMethod::RepositoryGrants,
            session_id: welcome.session_id.clone(),
            incarnation: welcome.incarnation.clone(),
            host_grant_id: RemoteGrantId::try_from(REMOTE_HOST_GRANT.to_owned())?,
            repositories: vec![GrantedRepository {
                grant_id: RemoteGrantId::try_from(REMOTE_GRANT.to_owned())?,
                label: ProtocolText::try_from(REMOTE_LABEL.to_owned())?,
                repository_path: REMOTE_PATH.to_owned(),
            }],
        }))
    }

    fn session_closed(&self, _: &RemoteSessionId) {}

    fn resolve_grant(&self, request: &RpcRequest<Self::Operation>) -> Result<RemoteGrantId> {
        if request.grant_id.as_str() != REMOTE_GRANT {
            return Err(Error::Validation { reason: "unexpected grant".to_owned() });
        }
        Ok(request.grant_id.clone())
    }

    fn matches_result(&self, operation: &Self::Operation, result: &Self::Output) -> bool {
        result.matches(operation)
    }

    async fn execute(
        &self,
        request: RpcRequest<Self::Operation>,
        _: Cancellation,
    ) -> Result<Self::Output> {
        if let Some((interrupt, stage)) = &self.interrupt {
            let selected = matches!(
                (stage, &request.params),
                (
                    InterruptedRead::First,
                    RepositoryOperation::Read(
                        ReadOperation::Remotes {} | ReadOperation::CommitIndexStatus { .. }
                    )
                ) | (
                    InterruptedRead::Progress,
                    RepositoryOperation::Read(ReadOperation::CommitIndexProgress { .. })
                ) | (
                    InterruptedRead::Activity,
                    RepositoryOperation::Read(ReadOperation::RepositoryActivity { .. })
                ) | (
                    InterruptedRead::Hotspots,
                    RepositoryOperation::Read(ReadOperation::CurrentFileHotspots { .. })
                ) | (
                    InterruptedRead::Coupling,
                    RepositoryOperation::Read(ReadOperation::Coupling { .. })
                )
            );
            if selected {
                interrupt.notify_one();
                return std::future::pending().await;
            }
        }
        match request.params {
            RepositoryOperation::Read(ReadOperation::Remotes {}) => {
                self.reads.fetch_add(1, Ordering::SeqCst);
                if self.repository_missing {
                    return Err(Error::RepositoryPathUnavailable {
                        path: std::path::PathBuf::from(REMOTE_PATH),
                    });
                }
                Ok(RepositoryResult::Read(ReadResult::Remotes(vec![RemoteEntry {
                    name: "origin".to_owned(),
                    sanitized_url: REMOTE_URL.to_owned(),
                }])))
            }
            RepositoryOperation::Read(ReadOperation::CommitIndexStatus { .. }) => {
                Ok(RepositoryResult::Read(ReadResult::CommitIndexStatus(HistoryIndexStatus {
                    refs: Vec::new(),
                    snapshot: INDEX_SNAPSHOT.to_owned(),
                    indexed_count: INDEXED_COUNT,
                    is_complete: !matches!(
                        self.interrupt.as_ref(),
                        Some((_, InterruptedRead::Progress))
                    ),
                    total_count: Some(INDEXED_COUNT),
                })))
            }
            _ => Err(Error::Validation { reason: "unexpected operation".to_owned() }),
        }
    }
}

struct NoHttp;

impl HttpTransport for NoHttp {
    fn send(&self, _request: Request) -> ResponseFuture<'_> {
        Box::pin(async { panic!("remote link resolution must not use the provider network") })
    }
}

#[test]
fn ci_insights_json_command_parses() {
    assert_invalid_app_data_directory(&["insights", "prs"]);
    let cli = Cli::try_parse_from(["gv", "insights", "ci", "--json"]).expect("parse");
    assert!(cli.global.json);
    assert_eq!(cli.command, Command::Insights { command: InsightsCommand::Ci { number: None } });
    let root = Cli::command();
    let insights = root.find_subcommand("insights").expect("insights");
    let ci = insights.find_subcommand("ci").expect("CI command");
    assert_eq!(ci.get_name(), "ci");
    assert!(ci.get_about().is_some());
}

#[test]
fn provider_not_found_is_not_reclassified_by_gv_insights_ci() {
    let missing = Error::ProviderResponse {
        provider: "github".to_owned(),
        status_code: shared_errors::PROVIDER_NOT_FOUND_STATUS,
        detail: "fixture repository missing".to_owned(),
    };
    let error = gitvane_cli::commands::insights::ci_collect_failure(missing.into())
        .expect_err("provider resource misses must retain their source");
    assert_eq!(error.code(), shared_errors::PROVIDER_NOT_FOUND_CODE);

    let denied = Error::ProviderResponse {
        provider: "github".to_owned(),
        status_code: reqwest::StatusCode::FORBIDDEN.as_u16(),
        detail: "fixture access denied".to_owned(),
    };
    let error = gitvane_cli::commands::insights::ci_collect_failure(denied.into())
        .expect_err("unrelated provider errors must remain failures");
    assert_eq!(error.code(), shared_errors::PROVIDER_RESPONSE_FAILURE_CODE);
}

#[test]
fn ci_session_loss_is_not_reported_as_repository_loss() {
    let cases = [Error::RemotePeerClosed, Error::RemoteSessionUnavailable];
    assert_eq!(cases.len(), 2);
    for error in cases {
        let output = gitvane_cli::commands::insights::ci_collect_failure(error.into())
            .expect("session loss is unavailable data");
        assert_eq!(output.result["kind"], "unavailable");
        assert_eq!(output.result["data"]["reason"], "remoteSession");
        assert_eq!(output.exit_code(), 0);
    }
}

#[tokio::test]
async fn remote_history_insights_session_loss_has_success_results() {
    let cases: &[(&[&str], InterruptedRead, &str, &str)] = &[
        (
            &["insights", "hotspots", "--since", "0"],
            InterruptedRead::Hotspots,
            "state",
            "remoteSession",
        ),
        (
            &["insights", "coupling", "src/a.ts"],
            InterruptedRead::Coupling,
            "status",
            "remoteSession",
        ),
    ];
    assert_eq!(cases.len(), 2);
    for (command, stage, state_field, reason) in cases {
        let reply = interrupted_remote_command(command, *stage).await;
        assert_eq!(reply["status"], "success", "{reply}");
        assert_eq!(reply["result"][*state_field], "unavailable", "{reply}");
        assert_eq!(reply["result"]["reason"], *reason, "{reply}");
        assert!(reply.get("code").is_none());
    }
}

#[test]
fn gv_insights_ci_renders_reprobed_repository_and_deleted_pr_outcomes() {
    let cases = [
        (CiInsightsUnavailableReason::RepositoryUnavailable, "repositoryUnavailable"),
        (CiInsightsUnavailableReason::HistoryIncomplete, "historyIncomplete"),
    ];
    assert_eq!(cases.len(), 2);
    for (reason, expected) in cases {
        let report = CiInsights::Unavailable { reason };
        let output = gitvane_cli::commands::insights::ci_output(&report).expect("gv CI output");
        assert_eq!(output.command, "insights.ci");
        assert_eq!(output.result["kind"], "unavailable");
        assert_eq!(output.result["data"]["reason"], expected);
        assert!(output.text.contains(expected));
    }
}

#[tokio::test]
async fn absent_repository_returns_typed_unavailable_result() {
    assert_invalid_app_data_directory(&["insights", "ci", "--number", "17"]);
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
    assert_invalid_remote_token().await;
    assert_invalid_remote_grant(&["insights", "ci"]).await;
    assert_invalid_remote_grant(&["insights", "prs"]).await;
}

#[tokio::test]
async fn repository_vanishing_after_authorization_remains_typed_unavailable() {
    let fixture = crate::common::repository();
    let global = GlobalArgs { repo: Some(fixture.path.clone()), ..GlobalArgs::default() };
    let target = gitvane_cli::Target::open(&global).await.expect("authorized repository");
    let moved = fixture.temp.path().join("moved-repository");
    std::fs::rename(&fixture.path, &moved).expect("move after authorization");
    let failure = target.read(ReadOperation::Status {}).await.expect_err("path vanished");
    assert_eq!(failure.code(), "repository_path_unavailable");
    let output = gitvane_cli::commands::insights::ci_collect_failure(failure)
        .expect("persisted unavailable result");
    assert_eq!(output.result["data"]["reason"], "repositoryUnavailable");
    std::fs::rename(&moved, &fixture.path).expect("restore repository");
    target.close().await.expect("close target");
}

#[tokio::test]
async fn pr_insights_closed_remote_session_is_typed_unavailable() {
    let global = GlobalArgs {
        remote: Some(std::path::PathBuf::from("/missing-runtime")),
        grant: Some(REMOTE_LABEL.to_owned()),
        ..GlobalArgs::default()
    };
    let output = gitvane_cli::commands::insights::prs(&global)
        .await
        .expect("remote PR insights must be unavailable");
    assert_eq!(output.result["kind"], "unavailable");
    assert_eq!(output.result["reason"], "remoteSession");
}

#[tokio::test(flavor = "multi_thread")]
async fn pr_insights_remote_session_loss_during_repository_read_is_unavailable() {
    let reply = interrupted_remote_command(&["insights", "prs"], InterruptedRead::First).await;
    assert_eq!(reply["status"], "success");
    assert_eq!(reply["result"]["reason"], "remoteSession");
}

#[tokio::test(flavor = "multi_thread")]
async fn pr_insights_active_grant_reports_unsynced_data() {
    assert_pr_insights_remote_repository(false, "syncedData").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn pr_insights_active_grant_with_missing_repository_is_unavailable() {
    assert_pr_insights_remote_repository(true, "repository").await;
}

async fn assert_pr_insights_remote_repository(repository_missing: bool, expected_reason: &str) {
    let directory = tempfile::tempdir().expect("directory");
    let runtime = directory.path().join("runtime");
    std::fs::create_dir(&runtime).expect("runtime directory");
    std::fs::set_permissions(&runtime, std::fs::Permissions::from_mode(REMOTE_RUNTIME_MODE))
        .expect("private runtime");
    std::fs::write(runtime.join("token"), REMOTE_TOKEN).expect("runtime token");
    let listener = UnixListener::bind(runtime.join("gitvane.sock")).expect("runtime socket");
    let reads = Arc::new(AtomicUsize::new(0));
    let server = RemoteServer::new(
        RemoteInsightsHost { reads: Arc::clone(&reads), interrupt: None, repository_missing },
        AuthSecret::from_bytes(REMOTE_TOKEN),
        RemoteIncarnationId::try_from("ci-insights-instance".to_owned()).expect("incarnation"),
        ProtocolText::try_from("fixture-version".to_owned()).expect("version"),
        TransportLimits::default(),
    )
    .expect("server");
    let serving = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("client connection");
        server.serve_private_stream(stream).await.expect("remote session");
    });
    let output = tokio::task::spawn_blocking(move || {
        Process::new(env!("CARGO_BIN_EXE_gv"))
            .arg("--remote")
            .arg(runtime)
            .args(["--grant", REMOTE_LABEL, "--json", "insights", "prs"])
            .output()
            .expect("gv output")
    })
    .await
    .expect("gv task");
    serving.await.expect("server task");
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).expect("gv reply");
    assert_eq!(reply["result"]["reason"], expected_reason);
    assert_eq!(reads.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn pr_insights_missing_local_repository_is_unavailable() {
    let fixture = crate::common::repository();
    let moved = fixture.temp.path().join("moved-repository");
    std::fs::rename(&fixture.path, &moved).expect("move repository after selection");
    let global = GlobalArgs { repo: Some(fixture.path.clone()), ..GlobalArgs::default() };
    let output = gitvane_cli::commands::insights::prs(&global)
        .await
        .expect("missing local repository is unavailable");
    assert_eq!(output.result["reason"], "repository");
    assert_eq!(output.exit_code(), 0);
}

#[tokio::test]
async fn pr_insights_missing_grant_is_an_authorization_error() {
    let global = GlobalArgs {
        remote: Some(std::path::PathBuf::from("/missing-runtime")),
        ..GlobalArgs::default()
    };
    let failure =
        gitvane_cli::commands::insights::prs(&global).await.expect_err("missing grant must fail");
    assert_eq!(failure.code(), "repository_not_in_session");
}

async fn assert_invalid_remote_token() {
    let directory = tempfile::tempdir().expect("directory");
    std::fs::write(directory.path().join("token"), INVALID_REMOTE_TOKEN).expect("token");
    let global = GlobalArgs {
        remote: Some(directory.path().to_path_buf()),
        grant: Some(REMOTE_LABEL.to_owned()),
        ..GlobalArgs::default()
    };
    let failure = gitvane_cli::commands::run(
        Command::Insights { command: InsightsCommand::Ci { number: None } },
        &global,
    )
    .await
    .expect_err("invalid token must fail");
    assert_eq!(failure.code(), "validation");
    assert_eq!(failure.class(), shared_errors::ErrorClass::InvalidInput);
}

async fn assert_invalid_remote_grant(command: &[&str]) {
    let directory = tempfile::tempdir().expect("directory");
    let runtime = directory.path().join("runtime");
    std::fs::create_dir(&runtime).expect("runtime directory");
    std::fs::set_permissions(&runtime, std::fs::Permissions::from_mode(REMOTE_RUNTIME_MODE))
        .expect("private runtime");
    std::fs::write(runtime.join("token"), REMOTE_TOKEN).expect("runtime token");
    let listener = UnixListener::bind(runtime.join("gitvane.sock")).expect("runtime socket");
    let server = RemoteServer::new(
        RemoteInsightsHost {
            reads: Arc::new(AtomicUsize::new(0)),
            interrupt: None,
            repository_missing: false,
        },
        AuthSecret::from_bytes(REMOTE_TOKEN),
        RemoteIncarnationId::try_from("ci-insights-instance".to_owned()).expect("incarnation"),
        ProtocolText::try_from("fixture-version".to_owned()).expect("version"),
        TransportLimits::default(),
    )
    .expect("server");
    let serving = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("client connection");
        server.serve_private_stream(stream).await
    });
    let arguments = command.iter().map(|argument| (*argument).to_owned()).collect::<Vec<_>>();
    let output = tokio::task::spawn_blocking(move || {
        Process::new(env!("CARGO_BIN_EXE_gv"))
            .arg("--remote")
            .arg(runtime)
            .args(["--grant", INVALID_REMOTE_GRANT, "--json"])
            .args(arguments)
            .output()
            .expect("gv output")
    })
    .await
    .expect("gv task");
    serving.abort();
    assert_eq!(output.status.code(), Some(i32::from(gitvane_cli::reply::EXIT_REFUSED)));
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).expect("gv reply");
    assert_eq!(reply["code"], "repository_not_in_session");
    assert_eq!(reply["class"], "refused");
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
        remote_account_id: REMOTE_ACCOUNT_ID.to_owned(),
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
            account_id: REMOTE_ACCOUNT_ID.to_owned(),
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
    let scope =
        AccountScope::new(instance, AccountId::new(REMOTE_ACCOUNT_ID).expect("account name"));
    let credential = BoundCredential::new(
        scope,
        api,
        AuthScheme::default_for(ProviderKind::GitHub),
        ApiToken::new("fixture-token").expect("token"),
    )
    .expect("credential");
    let adapter = Adapter::GitHub(Box::new(
        GithubAdapter::new(
            ApiClient::new(credential, Arc::new(NoHttp), SpendCaller::Cli).expect("API client"),
        )
        .expect("adapter"),
    ));
    let service = ProviderService::new(Arc::clone(&sql), Arc::clone(&sql), SpendCaller::Cli)
        .expect("service");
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

#[tokio::test(flavor = "multi_thread")]
async fn remote_ci_command_dispatch_reads_session_before_provider_unavailable() {
    let directory = tempfile::tempdir().expect("directory");
    let runtime = directory.path().join("runtime");
    std::fs::create_dir(&runtime).expect("runtime directory");
    std::fs::set_permissions(&runtime, std::fs::Permissions::from_mode(REMOTE_RUNTIME_MODE))
        .expect("private runtime");
    std::fs::write(runtime.join("token"), REMOTE_TOKEN).expect("runtime token");
    let listener = UnixListener::bind(runtime.join("gitvane.sock")).expect("runtime socket");
    let reads = Arc::new(AtomicUsize::new(0));
    let server = RemoteServer::new(
        RemoteInsightsHost {
            reads: Arc::clone(&reads),
            interrupt: None,
            repository_missing: false,
        },
        AuthSecret::from_bytes(REMOTE_TOKEN),
        RemoteIncarnationId::try_from("ci-insights-instance".to_owned()).expect("incarnation"),
        ProtocolText::try_from("fixture-version".to_owned()).expect("version"),
        TransportLimits::default(),
    )
    .expect("server");
    let serving = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("client connection");
        server.serve_private_stream(stream).await.expect("remote session");
    });
    let data_directory = directory.path().join("app-data");
    let output = tokio::task::spawn_blocking(move || {
        Process::new(env!("CARGO_BIN_EXE_gv"))
            .arg("--remote")
            .arg(runtime)
            .args(["--grant", REMOTE_LABEL, "--json", "insights", "ci", "--number", "17"])
            .env("GITVANE_DATA_DIR", data_directory)
            .output()
            .expect("gv output")
    })
    .await
    .expect("gv task");
    serving.await.expect("server task");
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).expect("gv reply");
    assert_eq!(reply["command"], "insights.ci");
    assert_eq!(reply["result"]["kind"], "unavailable");
    assert_eq!(reply["result"]["data"]["reason"], "providerUnavailable");
    assert_eq!(reads.load(Ordering::SeqCst), 1);
    let interrupted =
        interrupted_remote_command(&["insights", "ci", "--number", "17"], InterruptedRead::First)
            .await;
    assert_eq!(interrupted["status"], "success");
    assert_eq!(interrupted["result"]["kind"], "unavailable");
    assert_eq!(interrupted["result"]["data"]["reason"], "remoteSession");
}

pub(super) async fn interrupted_remote_command(
    command: &[&str],
    stage: InterruptedRead,
) -> serde_json::Value {
    let directory = tempfile::tempdir().expect("directory");
    let runtime = directory.path().join("runtime");
    std::fs::create_dir(&runtime).expect("runtime directory");
    std::fs::set_permissions(&runtime, std::fs::Permissions::from_mode(REMOTE_RUNTIME_MODE))
        .expect("private runtime");
    std::fs::write(runtime.join("token"), REMOTE_TOKEN).expect("runtime token");
    let listener = UnixListener::bind(runtime.join("gitvane.sock")).expect("runtime socket");
    let interrupt = Arc::new(Notify::new());
    let server = RemoteServer::new(
        RemoteInsightsHost {
            reads: Arc::new(AtomicUsize::new(0)),
            interrupt: Some((Arc::clone(&interrupt), stage)),
            repository_missing: false,
        },
        AuthSecret::from_bytes(REMOTE_TOKEN),
        RemoteIncarnationId::try_from("ci-insights-instance".to_owned()).expect("incarnation"),
        ProtocolText::try_from("fixture-version".to_owned()).expect("version"),
        TransportLimits::default(),
    )
    .expect("server");
    let serving = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("client connection");
        server.serve_private_stream(stream).await
    });
    let data_directory = directory.path().join("app-data");
    let arguments = command.iter().map(|argument| (*argument).to_owned()).collect::<Vec<_>>();
    let process = tokio::task::spawn_blocking(move || {
        Process::new(env!("CARGO_BIN_EXE_gv"))
            .arg("--remote")
            .arg(runtime)
            .args(["--grant", REMOTE_LABEL, "--json"])
            .args(arguments)
            .env("GITVANE_DATA_DIR", data_directory)
            .output()
            .expect("gv output")
    });
    tokio::time::timeout(REMOTE_READ_TIMEOUT, interrupt.notified())
        .await
        .expect("remote read must start");
    serving.abort();
    let output = tokio::time::timeout(REMOTE_READ_TIMEOUT, process)
        .await
        .expect("gv must finish")
        .expect("gv task");
    serde_json::from_slice(&output.stdout).expect("gv reply")
}
