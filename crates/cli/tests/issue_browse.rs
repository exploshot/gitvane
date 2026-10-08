use crate::common;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use clap::Parser;
use gitvane_cli::commands::issue::{
    IssueCommand, ProviderIssueCommand, ProviderIssueStateArg, TrackerCommand,
    provider_browse_with, provider_list_with, tracker_browse_with,
};
use gitvane_cli::{Cli, Command};
use gitvane_core::issue_trackers::{self, TrackerService};
use gitvane_core::provider_commands::{ProviderFuture, ProviderIssueBrowserSource};
use providers::contract::dto::{RepositoryPermissions, RepositorySummary};
use providers::contract::identity::{
    AccountId, AccountScope, ProviderInstance, RemoteRepositoryId,
};
use providers::transport::origin::InstanceOrigin;
use shared_errors::Error;
use shared_types::provider::{
    ProviderDeployment, ProviderIssuePage, ProviderIssueState, ProviderKind, ProviderRepository,
};
use shared_types::{RepositoryTrackerBinding, TrackerConnection};

const CONNECTION_ID: &str = "github|https://api.github.com:443|1";

fn provider_repository() -> ProviderRepository {
    ProviderRepository {
        connection_id: CONNECTION_ID.to_owned(),
        remote_id: "42".to_owned(),
        full_path: "team/repo".to_owned(),
        web_url: "https://github.com/team/repo".to_owned(),
        can_write: false,
    }
}

struct BrowserSource {
    scope: AccountScope,
    mapped: RepositorySummary,
}

impl BrowserSource {
    fn new() -> Self {
        let instance = ProviderInstance::new(
            ProviderKind::GitHub,
            ProviderDeployment::Cloud,
            InstanceOrigin::parse("https://api.github.com").unwrap(),
            InstanceOrigin::parse("https://github.com").unwrap(),
        );
        Self {
            scope: AccountScope::new(instance, AccountId::new("1").unwrap()),
            mapped: RepositorySummary {
                remote_id: RemoteRepositoryId::new("42").unwrap(),
                full_path: "team/repo".to_owned(),
                default_branch: None,
                is_fork: false,
                upstream: None,
                upstream_full_path: None,
                permissions: RepositoryPermissions::default(),
                web_url: "https://github.com/team/repo".to_owned(),
            },
        }
    }
}

impl ProviderIssueBrowserSource for BrowserSource {
    fn issue_browser_repository<'a>(
        &'a self,
        _: &'a ProviderRepository,
    ) -> ProviderFuture<'a, (AccountScope, RepositorySummary)> {
        Box::pin(async move { Ok((self.scope.clone(), self.mapped.clone())) })
    }
}

#[tokio::test]
async fn provider_list_passes_selected_open_and_closed_state() {
    for (selection, expected) in
        [("open", ProviderIssueState::Open), ("closed", ProviderIssueState::Closed)]
    {
        let parsed = Cli::try_parse_from([
            "gv",
            "issue",
            "provider",
            "list",
            "--connection-id",
            CONNECTION_ID,
            "--repository",
            "team/repo",
            "--state",
            selection,
        ])
        .unwrap();
        let Command::Issue {
            command: IssueCommand::Provider { command: ProviderIssueCommand::List { state, .. } },
        } = parsed.command
        else {
            panic!("provider list command was not parsed");
        };
        let output = provider_list_with(
            provider_repository(),
            Some("next".to_owned()),
            state.into(),
            |repository, cursor, actual| async move {
                assert_eq!(repository.full_path, "team/repo");
                assert_eq!(cursor.as_deref(), Some("next"));
                assert_eq!(actual, expected);
                Ok(ProviderIssuePage { items: Vec::new(), records: Vec::new(), next_cursor: None })
            },
        )
        .await
        .unwrap();
        assert_eq!(output.command, "issue.provider.list");
    }
    let default = Cli::try_parse_from([
        "gv",
        "issue",
        "provider",
        "list",
        "--connection-id",
        CONNECTION_ID,
        "--repository",
        "team/repo",
    ])
    .unwrap();
    assert!(matches!(
        default.command,
        Command::Issue {
            command: IssueCommand::Provider {
                command: ProviderIssueCommand::List { state: ProviderIssueStateArg::Open, .. }
            }
        }
    ));
    assert!(
        Cli::try_parse_from([
            "gv",
            "issue",
            "provider",
            "list",
            "--connection-id",
            CONNECTION_ID,
            "--repository",
            "team/repo",
            "--state",
            "merged",
        ])
        .is_err()
    );
}

#[tokio::test]
async fn provider_browse_validates_account_and_repository_before_opening() {
    let source = BrowserSource::new();
    let opened = AtomicBool::new(false);
    let output = provider_browse_with(&source, provider_repository(), 7, |url| {
        assert_eq!(url, "https://github.com/team/repo/issues/7");
        opened.store(true, Ordering::SeqCst);
        Ok(())
    })
    .await
    .unwrap();
    assert!(opened.load(Ordering::SeqCst));
    assert_eq!(output.command, "issue.provider.browse");

    let mut wrong_account = provider_repository();
    wrong_account.connection_id = "another".to_owned();
    let opened = AtomicBool::new(false);
    let refused = provider_browse_with(&source, wrong_account, 7, |_| {
        opened.store(true, Ordering::SeqCst);
        Ok(())
    })
    .await
    .unwrap_err();
    assert_eq!(refused.code(), "validation");
    assert!(!opened.load(Ordering::SeqCst));

    let mut changed = BrowserSource::new();
    changed.mapped.remote_id = RemoteRepositoryId::new("99").unwrap();
    let opened = AtomicBool::new(false);
    let refused = provider_browse_with(&changed, provider_repository(), 7, |_| {
        opened.store(true, Ordering::SeqCst);
        Ok(())
    })
    .await
    .unwrap_err();
    assert_eq!(refused.code(), "validation");
    assert!(!opened.load(Ordering::SeqCst));

    let mut changed_path = BrowserSource::new();
    changed_path.mapped.full_path = "team/renamed".to_owned();
    let opened = AtomicBool::new(false);
    let refused = provider_browse_with(&changed_path, provider_repository(), 7, |_| {
        opened.store(true, Ordering::SeqCst);
        Ok(())
    })
    .await
    .unwrap_err();
    assert_eq!(refused.code(), "validation");
    assert!(!opened.load(Ordering::SeqCst));

    let opened = AtomicBool::new(false);
    let refused = provider_browse_with(&source, provider_repository(), 0, |_| {
        opened.store(true, Ordering::SeqCst);
        Ok(())
    })
    .await
    .unwrap_err();
    assert_ne!(refused.exit_code(), 0);
    assert!(!opened.load(Ordering::SeqCst));
}

#[tokio::test]
async fn provider_browse_reports_opener_failure() {
    let failure = provider_browse_with(&BrowserSource::new(), provider_repository(), 7, |_| {
        Err(Error::Ipc { detail: "browser unavailable".to_owned() })
    })
    .await
    .unwrap_err();
    assert!(failure.message().contains("browser unavailable"));
}

#[test]
fn provider_browse_refuses_missing_account_before_opening() {
    let directory = tempfile::tempdir().unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["issue", "provider", "browse", "unknown", "team/repo", "7", "--json"])
        .env("GITVANE_DATA_DIR", directory.path())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(3));
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    common::assert_failure(&reply, "record_not_found", "not_found");
}

#[test]
fn tracker_browse_parses_positional_connection_and_issue() {
    let parsed =
        Cli::try_parse_from(["gv", "issue", "tracker", "browse", "tracker", "NGG-7"]).unwrap();
    assert!(matches!(
        parsed.command,
        Command::Issue {
            command: IssueCommand::Tracker {
                command: TrackerCommand::Browse { connection_id, issue_id }
            }
        } if connection_id == "tracker" && issue_id == "NGG-7"
    ));
}

#[test]
fn tracker_browse_binary_refuses_unbound_repository() {
    let fixture = common::repository();
    let data_dir = fixture.temp.path().join("app-data");
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["issue", "tracker", "browse", "tracker", "NGG-7", "--repo"])
        .arg(&fixture.path)
        .arg("--json")
        .env("GITVANE_DATA_DIR", &data_dir)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    common::assert_failure(&reply, "validation", "invalid_input");
}

#[tokio::test]
async fn tracker_browse_preserves_repository_binding_and_reports_opener_failure() {
    let fixture = common::repository();
    let other = common::repository();
    let database = Arc::new(store::open_app_sql_store(fixture.temp.path()).unwrap());
    let service = TrackerService::new(Arc::clone(&database));
    store::put_tracker_connection(
        &database,
        &TrackerConnection {
            connection_id: "tracker".to_owned(),
            base_url: "https://tracker.example/".to_owned(),
            label: "Tracker".to_owned(),
        },
    )
    .unwrap();
    store::put_repository_tracker_binding(
        &database,
        &RepositoryTrackerBinding {
            repository_path: fixture.path.to_str().unwrap().to_owned(),
            connection_id: "tracker".to_owned(),
            prefixes: vec!["NGG".to_owned()],
        },
    )
    .unwrap();
    let admitted = |store: Arc<store::SqlStore>, path: String| async move {
        issue_trackers::get_bindings_impl(&store, &path)
    };
    let output = tracker_browse_with(
        &service,
        fixture.path.to_str().unwrap().to_owned(),
        "tracker".to_owned(),
        "NGG-7".to_owned(),
        admitted,
        |url| {
            assert_eq!(url, "https://tracker.example/issue/NGG-7");
            Ok(())
        },
    )
    .await
    .unwrap();
    assert_eq!(output.command, "issue.tracker.browse");

    let opened = AtomicBool::new(false);
    let refusal = tracker_browse_with(
        &service,
        other.path.to_str().unwrap().to_owned(),
        "tracker".to_owned(),
        "NGG-7".to_owned(),
        admitted,
        |_| {
            opened.store(true, Ordering::SeqCst);
            Ok(())
        },
    )
    .await
    .unwrap_err();
    assert_eq!(refusal.code(), "validation");
    assert!(!opened.load(Ordering::SeqCst));

    let opened = AtomicBool::new(false);
    let refusal = tracker_browse_with(
        &service,
        fixture.path.to_str().unwrap().to_owned(),
        "tracker".to_owned(),
        "OTHER-7".to_owned(),
        admitted,
        |_| {
            opened.store(true, Ordering::SeqCst);
            Ok(())
        },
    )
    .await
    .unwrap_err();
    assert_eq!(refusal.code(), "validation");
    assert!(!opened.load(Ordering::SeqCst));

    let failure = tracker_browse_with(
        &service,
        fixture.path.to_str().unwrap().to_owned(),
        "tracker".to_owned(),
        "NGG-7".to_owned(),
        admitted,
        |_| Err(Error::Ipc { detail: "browser unavailable".to_owned() }),
    )
    .await
    .unwrap_err();
    assert!(failure.message().contains("browser unavailable"));
}
