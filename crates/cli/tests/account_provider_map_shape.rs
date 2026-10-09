use clap::Parser;
use gitvane_cli::commands::account::provider_map_output;
use gitvane_cli::commands::account::{AccountCommand, ProviderAccountCommand};
use gitvane_cli::commands::issue::{IssueCommand, ProviderIssueCommand};
use gitvane_cli::reply::Reply;
use gitvane_cli::{Cli, Command};
use gitvane_core::provider_commands::map_account_repository;
use providers::contract::dto::{RepositoryPermissions, RepositorySummary};
use providers::contract::identity::{ProviderKind, RemoteRepositoryId, RepositoryLocator};
use serde_json::{Value, json};
use shared_errors::Error;
use shared_types::provider::ProviderRepository;
use shared_types::{MappedProviderRepository, StaleRemoteUrl};

const CONNECTION_ID: &str = "gitlab|https://gitlab.com|1";
const GITHUB_CONNECTION_ID: &str = "github|https://github.com|1";
const REMOTE_ID: &str = "42";
const OTHER_REMOTE_ID: &str = "43";
const OLD_PATH: &str = "example/old-name";
const NEW_PATH: &str = "example/new-name";
const WEB_URL: &str = "https://gitlab.com/example/new-name";
const OLD_WEB_URL: &str = "https://gitlab.com/example/old-name";
const GITHUB_WEB_URL: &str = "https://github.com/example/old-name";
const COMMAND: &str = "account.provider.map";
const MOVED_STATUS: u16 = 301;
const FORBIDDEN_STATUS: u16 = 403;
const ISSUE_NUMBER: &str = "7";

fn mapped(stale_remote_url: Option<StaleRemoteUrl>) -> MappedProviderRepository {
    MappedProviderRepository {
        repository: ProviderRepository {
            connection_id: CONNECTION_ID.to_owned(),
            remote_id: REMOTE_ID.to_owned(),
            full_path: NEW_PATH.to_owned(),
            web_url: WEB_URL.to_owned(),
            can_write: false,
        },
        stale_remote_url,
    }
}

fn reply_json(mapped: &MappedProviderRepository) -> Value {
    let output = provider_map_output(mapped).unwrap();
    serde_json::from_str(&Reply::from_output(&output).to_json().unwrap()).unwrap()
}

#[test]
fn a_renamed_project_maps_to_its_current_path_with_the_stale_remote_hint() {
    let json = reply_json(&mapped(Some(StaleRemoteUrl {
        remote_full_path: OLD_PATH.to_owned(),
        current_full_path: NEW_PATH.to_owned(),
    })));

    assert_eq!(json["status"], "success");
    assert_eq!(json["command"], COMMAND);
    assert_eq!(
        json["result"],
        json!({
            "repository": {
                "connectionId": CONNECTION_ID,
                "remoteId": REMOTE_ID,
                "fullPath": NEW_PATH,
                "webUrl": WEB_URL,
                "canWrite": false,
            },
            "staleRemoteUrl": {
                "remoteFullPath": OLD_PATH,
                "currentFullPath": NEW_PATH,
            },
        })
    );
}

#[test]
fn an_unrenamed_project_maps_without_a_stale_remote_hint() {
    let json = reply_json(&mapped(None));

    let result = json["result"].as_object().unwrap();
    assert_eq!(result.len(), 1);
    assert_eq!(json["result"]["repository"]["fullPath"], NEW_PATH);
    assert!(!result.contains_key("staleRemoteUrl"));
}

#[test]
fn the_text_rendering_names_the_current_path_and_the_stale_remote() {
    let output = provider_map_output(&mapped(Some(StaleRemoteUrl {
        remote_full_path: OLD_PATH.to_owned(),
        current_full_path: NEW_PATH.to_owned(),
    })))
    .unwrap();

    let text = &output.text;
    assert!(text.contains(NEW_PATH), "{text}");
    assert!(text.contains(OLD_PATH), "{text}");
}

#[tokio::test]
async fn repo_less_gitlab_mapping_uses_the_numeric_id_after_a_moved_path() {
    let locator = RepositoryLocator::parse(OLD_PATH).unwrap();
    let path_called = std::cell::Cell::new(false);
    let mapped = map_account_repository(
        CONNECTION_ID,
        ProviderKind::GitLab,
        &locator,
        Some(REMOTE_ID),
        || {
            path_called.set(true);
            async {
                Err(Error::ProviderResponse {
                    provider: "gitlab".to_owned(),
                    status_code: MOVED_STATUS,
                    detail: "old path moved".to_owned(),
                })
            }
        },
        |id| async move {
            assert_eq!(id.as_str(), REMOTE_ID);
            Ok(RepositorySummary {
                remote_id: RemoteRepositoryId::new(REMOTE_ID).unwrap(),
                full_path: NEW_PATH.to_owned(),
                default_branch: None,
                is_fork: false,
                upstream: None,
                upstream_full_path: None,
                permissions: RepositoryPermissions::default(),
                web_url: WEB_URL.to_owned(),
            })
        },
    )
    .await
    .unwrap();

    assert!(path_called.get());
    assert_eq!(mapped.repository.remote_id, REMOTE_ID);
    assert_eq!(mapped.repository.full_path, NEW_PATH);
    assert_eq!(mapped.stale_remote_url.as_ref().unwrap().remote_full_path, OLD_PATH);
    let result = reply_json(&mapped);
    assert_eq!(result["result"]["repository"]["fullPath"], NEW_PATH);
}

#[tokio::test]
async fn repo_less_gitlab_mapping_uses_the_project_at_a_reassigned_remote_path() {
    let locator = RepositoryLocator::parse(OLD_PATH).unwrap();
    let path_called = std::cell::Cell::new(false);
    let id_called = std::cell::Cell::new(false);
    let mapped = map_account_repository(
        CONNECTION_ID,
        ProviderKind::GitLab,
        &locator,
        Some(REMOTE_ID),
        || {
            path_called.set(true);
            async {
                Ok(RepositorySummary {
                    remote_id: RemoteRepositoryId::new(OTHER_REMOTE_ID).unwrap(),
                    full_path: OLD_PATH.to_owned(),
                    default_branch: None,
                    is_fork: false,
                    upstream: None,
                    upstream_full_path: None,
                    permissions: RepositoryPermissions::default(),
                    web_url: OLD_WEB_URL.to_owned(),
                })
            }
        },
        |_| {
            id_called.set(true);
            async { Err(Error::Validation { reason: "id lookup must not run".to_owned() }) }
        },
    )
    .await
    .unwrap();

    assert!(path_called.get());
    assert!(!id_called.get());
    assert_eq!(mapped.repository.remote_id, OTHER_REMOTE_ID);
    assert_eq!(mapped.repository.full_path, OLD_PATH);
    assert_eq!(mapped.stale_remote_url, None);
    let result = reply_json(&mapped);
    assert_eq!(result["result"]["repository"]["remoteId"], OTHER_REMOTE_ID);
}

#[tokio::test]
async fn repo_less_gitlab_mapping_rejects_a_non_numeric_project_id() {
    let locator = RepositoryLocator::parse(OLD_PATH).unwrap();
    let mapped = map_account_repository(
        CONNECTION_ID,
        ProviderKind::GitLab,
        &locator,
        Some(OLD_PATH),
        || async {
            Err(Error::ProviderResponse {
                provider: "gitlab".to_owned(),
                status_code: MOVED_STATUS,
                detail: "old path moved".to_owned(),
            })
        },
        |_| async { Err(Error::Validation { reason: "by-id must not run".to_owned() }) },
    )
    .await;
    assert!(matches!(mapped, Err(Error::Validation { .. })), "{mapped:?}");
}

#[tokio::test]
async fn repo_less_gitlab_mapping_rejects_an_id_lookup_still_naming_the_missing_path() {
    let locator = RepositoryLocator::parse(OLD_PATH).unwrap();
    let mapped = map_account_repository(
        CONNECTION_ID,
        ProviderKind::GitLab,
        &locator,
        Some(REMOTE_ID),
        || async {
            Err(Error::ProviderResponse {
                provider: "gitlab".to_owned(),
                status_code: MOVED_STATUS,
                detail: "old path moved".to_owned(),
            })
        },
        |_| async {
            Ok(RepositorySummary {
                remote_id: RemoteRepositoryId::new(REMOTE_ID).unwrap(),
                full_path: OLD_PATH.to_owned(),
                default_branch: None,
                is_fork: false,
                upstream: None,
                upstream_full_path: None,
                permissions: RepositoryPermissions::default(),
                web_url: OLD_WEB_URL.to_owned(),
            })
        },
    )
    .await;

    assert!(matches!(mapped, Err(Error::ProviderResponse { status_code: MOVED_STATUS, .. })));
}

#[tokio::test]
async fn repo_less_gitlab_mapping_does_not_use_the_cached_id_after_an_access_error() {
    let locator = RepositoryLocator::parse(OLD_PATH).unwrap();
    let id_called = std::cell::Cell::new(false);
    let mapped = map_account_repository(
        CONNECTION_ID,
        ProviderKind::GitLab,
        &locator,
        Some(REMOTE_ID),
        || async {
            Err(Error::ProviderResponse {
                provider: "gitlab".to_owned(),
                status_code: FORBIDDEN_STATUS,
                detail: "access denied".to_owned(),
            })
        },
        |_| {
            id_called.set(true);
            async { Err(Error::Validation { reason: "id lookup must not run".to_owned() }) }
        },
    )
    .await;

    assert!(!id_called.get());
    assert!(matches!(mapped, Err(Error::ProviderResponse { status_code: FORBIDDEN_STATUS, .. })));
}

#[tokio::test]
async fn repo_less_gitlab_mapping_refuses_a_different_project_at_the_cached_id() {
    let locator = RepositoryLocator::parse(OLD_PATH).unwrap();
    let mapped = map_account_repository(
        CONNECTION_ID,
        ProviderKind::GitLab,
        &locator,
        Some(REMOTE_ID),
        || async {
            Err(Error::ProviderResponse {
                provider: "gitlab".to_owned(),
                status_code: MOVED_STATUS,
                detail: "old path moved".to_owned(),
            })
        },
        |_| async {
            Ok(RepositorySummary {
                remote_id: RemoteRepositoryId::new(OTHER_REMOTE_ID).unwrap(),
                full_path: NEW_PATH.to_owned(),
                default_branch: None,
                is_fork: false,
                upstream: None,
                upstream_full_path: None,
                permissions: RepositoryPermissions::default(),
                web_url: WEB_URL.to_owned(),
            })
        },
    )
    .await;
    assert!(matches!(mapped, Err(Error::ProviderRepositoryIdentityChanged { .. })), "{mapped:?}");
}

#[tokio::test]
async fn repo_less_github_mapping_rejects_a_reassigned_cached_path() {
    let locator = RepositoryLocator::parse(OLD_PATH).unwrap();
    let mapped = map_account_repository(
        GITHUB_CONNECTION_ID,
        ProviderKind::GitHub,
        &locator,
        Some(REMOTE_ID),
        || async {
            Ok(RepositorySummary {
                remote_id: RemoteRepositoryId::new(OTHER_REMOTE_ID).unwrap(),
                full_path: OLD_PATH.to_owned(),
                default_branch: None,
                is_fork: false,
                upstream: None,
                upstream_full_path: None,
                permissions: RepositoryPermissions::default(),
                web_url: GITHUB_WEB_URL.to_owned(),
            })
        },
        |_| async { Err(Error::Validation { reason: "id lookup must not run".to_owned() }) },
    )
    .await;

    assert!(matches!(
        mapped,
        Err(Error::ProviderRepositoryIdentityChanged { full_path }) if full_path == OLD_PATH
    ));
}

#[test]
fn gv_account_map_and_issue_provider_accept_a_numeric_project_id() {
    let map = Cli::try_parse_from([
        "gv",
        "account",
        "provider",
        "map",
        "--connection-id",
        CONNECTION_ID,
        "--full-path",
        OLD_PATH,
        "--remote-id",
        REMOTE_ID,
    ])
    .unwrap();
    assert!(matches!(map.command, Command::Account { command: AccountCommand::Provider {
        command: ProviderAccountCommand::Map { remote_id: Some(id), .. }
    } } if id == REMOTE_ID));

    let mut tested = 0;
    for action in ["list", "show", "browse"] {
        let mut args = vec!["gv", "issue", "provider", action];
        if action == "browse" {
            args.extend([CONNECTION_ID, OLD_PATH, ISSUE_NUMBER]);
        } else {
            args.extend(["--connection-id", CONNECTION_ID, "--repository", OLD_PATH]);
            if action == "show" {
                args.push(ISSUE_NUMBER);
            }
        }
        args.extend(["--remote-id", REMOTE_ID]);
        let parsed = Cli::try_parse_from(args).unwrap();
        let id = match parsed.command {
            Command::Issue {
                command:
                    IssueCommand::Provider { command: ProviderIssueCommand::List { remote_id, .. } },
            }
            | Command::Issue {
                command:
                    IssueCommand::Provider { command: ProviderIssueCommand::Show { remote_id, .. } },
            }
            | Command::Issue {
                command:
                    IssueCommand::Provider { command: ProviderIssueCommand::Browse { remote_id, .. } },
            } => remote_id,
            other => panic!("unexpected command: {other:?}"),
        };
        assert_eq!(id.as_deref(), Some(REMOTE_ID));
        tested += 1;
    }
    assert!(tested > 0);
}
