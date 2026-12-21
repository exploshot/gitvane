use clap::Parser;
use gitvane_cli::{
    Cli,
    commands::pr::{InboxCommand, PrCommand, ViewCommand},
};
use serde_json::Value;
use shared_types::pr_query::{PrQuery, PrQueryState};
use shared_types::pull_request_inbox::{PrInboxBucket, PrInboxListRequest, PrInboxStateScope};
use shared_types::pull_request_inbox::{PrInboxFilter, SavedPrInboxFilterInput};
use shared_types::saved_pr_view_ipc::SavedPrViewInput;
use std::collections::{HashMap, VecDeque};
use std::ffi::OsString;
use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use store::{
    CredentialReference, ProviderAccountRecord, ProviderHost, RecordId, StoredDeployment,
    StoredProviderKind,
};
use tokio::sync::Notify;

const ACCOUNT_ONE: &str = "one";
const ACCOUNT_TWO: &str = "two";
const PROVIDER_HOST: &str = "github.com";
const PROVIDER_ORIGIN: &str = "https://github.com:443";
const FILTER_NAME: &str = "Needles";
const VIEW_NAME: &str = "Shared name";
const PROVIDER_POLL_INTERVAL_SECONDS: u64 = 3_600;
const LONG_POLL_START_SECONDS: i64 = 1_700_000_000;
const LONG_POLL_ELAPSED_SECONDS: i64 = 61;
const LONG_POLL_CONTENTION_WAIT_MS: u64 = 50;
#[cfg(unix)]
const GUI_OWNER_LOCK_SUFFIX: &str = "-gui.lock";

#[cfg(unix)]
fn gui_owner_lock_is_free(data_dir: &Path) -> bool {
    let lock_path =
        store::sidecar_path(&store::durable_engine_path(data_dir), GUI_OWNER_LOCK_SUFFIX);
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(lock_path)
        .expect("GUI owner lock file");
    match rustix::fs::flock(&lock, rustix::fs::FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => {
            rustix::fs::flock(&lock, rustix::fs::FlockOperation::Unlock)
                .expect("release GUI owner probe");
            true
        }
        Err(rustix::io::Errno::WOULDBLOCK) => false,
        Err(error) => panic!("GUI owner probe failed: {error}"),
    }
}

fn close_gui_owner(sql: &store::SqlStore, data_dir: &Path) {
    #[cfg(unix)]
    assert!(!gui_owner_lock_is_free(data_dir));
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    runtime.block_on(sql.close()).expect("close GUI owner");
    #[cfg(unix)]
    assert!(gui_owner_lock_is_free(data_dir));
    #[cfg(not(unix))]
    let _ = data_dir;
}

struct TestClock(AtomicI64);

impl providers::contract::time::Clock for TestClock {
    fn unix_seconds(&self) -> Result<i64, shared_errors::Error> {
        Ok(self.0.load(Ordering::SeqCst))
    }
}

struct PollHold {
    started: Notify,
    release: Notify,
}

fn json_command(data_dir: &Path, arguments: &[&str]) -> (i32, Value) {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--json")
        .args(arguments)
        .env("GITVANE_DATA_DIR", data_dir)
        .output()
        .expect("gv output");
    assert!(output.stderr.is_empty(), "{}", String::from_utf8_lossy(&output.stderr));
    (
        output.status.code().expect("gv exit code"),
        serde_json::from_slice(&output.stdout).expect("gv JSON reply"),
    )
}

fn human_command(data_dir: &Path, arguments: &[&str]) -> (i32, String) {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(arguments)
        .env("GITVANE_DATA_DIR", data_dir)
        .output()
        .expect("gv output");
    assert!(output.stderr.is_empty(), "{}", String::from_utf8_lossy(&output.stderr));
    (
        output.status.code().expect("gv exit code"),
        String::from_utf8(output.stdout).expect("gv human output"),
    )
}

fn account(sql: &store::SqlStore, remote_account_id: &str) -> String {
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    runtime.block_on(account_async(sql, remote_account_id))
}

async fn account_async(sql: &store::SqlStore, remote_account_id: &str) -> String {
    let id = RecordId::generate().expect("account id");
    sql.upsert_provider_account(ProviderAccountRecord {
        id: id.clone(),
        provider_kind: StoredProviderKind::GitHub,
        deployment: StoredDeployment::Cloud,
        host: ProviderHost::parse(PROVIDER_HOST).expect("provider host"),
        origin: PROVIDER_ORIGIN.to_owned(),
        remote_account_id: remote_account_id.to_owned(),
        credential_reference: CredentialReference::parse(&format!(
            "keychain:{PROVIDER_HOST}/{remote_account_id}"
        ))
        .expect("credential reference"),
        login: Some(remote_account_id.to_owned()),
    })
    .await
    .expect("provider account");
    id.as_str().to_owned()
}

fn view_input() -> String {
    serde_json::to_string(&SavedPrViewInput {
        id: None,
        name: VIEW_NAME.to_owned(),
        filter: PrQuery::State(PrQueryState::Open),
        sort_order: 40,
    })
    .expect("view payload")
}

#[test]
fn pr_inbox_command_tree_and_existing_commands_parse() {
    for arguments in [
        vec!["gv", "pr", "list"],
        vec!["gv", "pr", "sync"],
        vec!["gv", "pr", "inbox", "sweep"],
        vec!["gv", "pr", "inbox", "poll"],
        vec!["gv", "pr", "inbox", "list"],
        vec!["gv", "pr", "inbox", "filter", "list"],
        vec!["gv", "pr", "inbox", "filter", "upsert", "--payload", "{}"],
        vec!["gv", "pr", "inbox", "filter", "delete", "--filter-id", "filter"],
        vec!["gv", "pr", "view", "list", "--provider-account-id", ACCOUNT_ONE],
        vec!["gv", "pr", "view", "upsert", "--provider-account-id", ACCOUNT_ONE, "--payload", "{}"],
        vec![
            "gv",
            "pr",
            "view",
            "delete",
            "--provider-account-id",
            ACCOUNT_ONE,
            "--view-id",
            "view",
        ],
        vec![
            "gv",
            "pr",
            "view",
            "reorder",
            "--provider-account-id",
            ACCOUNT_ONE,
            "--ordered-id",
            "view",
        ],
        vec!["gv", "pr", "view", "preview", "--provider-account-id", ACCOUNT_ONE, "--query", "{}"],
        vec!["gv", "pr", "view", "matches", "--provider-account-id", ACCOUNT_ONE, "--query", "{}"],
        vec!["gv", "pr", "link", "resolve"],
        vec!["gv", "pr", "link", "local", "--remote-url", "https://github.com/a/b"],
        vec!["gv", "pr", "link", "local", "--local-repository-id", "repository"],
        vec![
            "gv",
            "pr",
            "link",
            "branch",
            "--remote-ref-name",
            "refs/remotes/origin/topic",
            "--expected-oid",
            "a",
        ],
        vec![
            "gv",
            "pr",
            "start-check",
            "--remote-ref-name",
            "refs/remotes/origin/topic",
            "--expected-oid",
            "a",
        ],
    ] {
        assert!(Cli::try_parse_from(arguments).is_ok());
    }
    let mut scoped = PrCommand::Inbox {
        command: InboxCommand::List {
            bucket: gitvane_cli::commands::pr::InboxBucketArg::Authored,
            state: gitvane_cli::commands::pr::PrStateArg::Open,
            limit: 1,
            provider_account_id: None,
            include_drafts: false,
            query: None,
        },
    };
    scoped.enforce_mcp_account_scope(ACCOUNT_ONE).expect("grant injected");
    assert!(scoped.enforce_mcp_account_scope(ACCOUNT_TWO).is_err());
    let mut foreign = PrCommand::View {
        command: ViewCommand::List { provider_account_id: ACCOUNT_TWO.to_owned() },
    };
    assert!(foreign.enforce_mcp_account_scope(ACCOUNT_ONE).is_err());
}

#[test]
fn existing_pr_list_and_sync_keep_repository_scoping() {
    let fixture = crate::common::repository();
    let data_dir = fixture.temp.path().join("app");
    let sql = store::open_app_sql_store(&data_dir).expect("store");
    close_gui_owner(&sql, &data_dir);
    drop(sql);
    let repository = fixture.path.to_str().expect("repository path");
    for command in ["list", "sync"] {
        let (exit, reply) = json_command(&data_dir, &["pr", command, "--repo", repository]);
        assert_eq!(exit, 3, "{reply}");
        assert_eq!(reply["code"], "record_not_found");
    }
}

#[test]
fn inbox_filter_crud_has_typed_json_and_human_listing() {
    let directory = tempfile::tempdir().expect("directory");
    let data_dir = directory.path().join("app");
    let sql = store::open_app_sql_store(&data_dir).expect("store");
    close_gui_owner(&sql, &data_dir);
    drop(sql);
    let payload = serde_json::to_string(&SavedPrInboxFilterInput {
        id: None,
        name: FILTER_NAME.to_owned(),
        filter: PrInboxFilter { query: None, include_drafts: true },
        sort_order: 3,
    })
    .expect("filter payload");
    let (created_exit, created) =
        json_command(&data_dir, &["pr", "inbox", "filter", "upsert", "--payload", &payload]);
    assert_eq!(created_exit, 0, "{created}");
    let id = created["result"]["id"].as_str().expect("filter id");
    let (listed_exit, listed) = json_command(&data_dir, &["pr", "inbox", "filter", "list"]);
    assert_eq!(listed_exit, 0, "{listed}");
    let filters = listed["result"]["filters"].as_array().expect("filter array");
    assert_eq!(filters.len(), 1);
    assert_eq!(filters[0]["id"], id);
    assert_eq!(filters[0]["name"], FILTER_NAME);
    let (human_exit, human) = human_command(&data_dir, &["pr", "inbox", "filter", "list"]);
    assert_eq!(human_exit, 0);
    assert!(human.contains("Saved inbox filters"));
    assert!(human.contains(FILTER_NAME));
    let (deleted_exit, deleted) =
        json_command(&data_dir, &["pr", "inbox", "filter", "delete", "--filter-id", id]);
    assert_eq!(deleted_exit, 0, "{deleted}");
    let (empty_exit, empty) = json_command(&data_dir, &["pr", "inbox", "filter", "list"]);
    assert_eq!(empty_exit, 0);
    assert_eq!(empty["result"]["filters"].as_array().expect("filter array").len(), 0);
}

#[test]
fn empty_inbox_list_has_typed_page_and_human_table() {
    let directory = tempfile::tempdir().expect("directory");
    let data_dir = directory.path().join("app");
    let sql = store::open_app_sql_store(&data_dir).expect("store");
    close_gui_owner(&sql, &data_dir);
    drop(sql);
    let (json_exit, page) = json_command(&data_dir, &["pr", "inbox", "list", "--limit", "1"]);
    assert_eq!(json_exit, 0, "{page}");
    assert_eq!(page["result"]["bucket"], "authored");
    assert_eq!(page["result"]["items"].as_array().expect("inbox items").len(), 0);
    let (human_exit, human) = human_command(&data_dir, &["pr", "inbox", "list"]);
    assert_eq!(human_exit, 0);
    assert!(human.starts_with("Pull request inbox (0 of 0)\n"));
    assert!(human.contains("NUMBER"));
    let (sweep_exit, sweep) = json_command(&data_dir, &["pr", "inbox", "sweep"]);
    assert_eq!(sweep_exit, 0, "{sweep}");
    assert_eq!(sweep["result"]["changed"], false);
    assert_eq!(sweep["result"]["accounts"].as_array().expect("sweep accounts").len(), 0);
    let (poll_exit, poll) = json_command(&data_dir, &["pr", "inbox", "poll"]);
    assert_eq!(poll_exit, 0, "{poll}");
    assert_eq!(poll["result"]["changed"], false);
    assert!(poll["result"]["nextPollAfterSeconds"].as_u64().expect("poll delay") > 0);
}

#[test]
fn saved_views_order_deterministically_and_reject_cross_account_mutation() {
    let directory = tempfile::tempdir().expect("directory");
    let data_dir = directory.path().join("app");
    let sql = store::open_app_sql_store(&data_dir).expect("store");
    let first = account(&sql, ACCOUNT_ONE);
    let second = account(&sql, ACCOUNT_TWO);
    assert_ne!(first, second);
    close_gui_owner(&sql, &data_dir);
    drop(sql);
    let payload = view_input();
    let (first_exit, first_created) = json_command(
        &data_dir,
        &["pr", "view", "upsert", "--provider-account-id", &first, "--payload", &payload],
    );
    assert_eq!(first_exit, 0, "{first_created}");
    let first_view = first_created["result"]["id"].as_str().expect("first view id");
    let (second_exit, second_created) = json_command(
        &data_dir,
        &["pr", "view", "upsert", "--provider-account-id", &second, "--payload", &payload],
    );
    assert_eq!(second_exit, 0, "{second_created}");
    let second_view = second_created["result"]["id"].as_str().expect("second view id");
    assert_ne!(first_view, second_view);
    let (list_exit, first_list) =
        json_command(&data_dir, &["pr", "view", "list", "--provider-account-id", &first]);
    assert_eq!(list_exit, 0, "{first_list}");
    let views = first_list["result"]["views"].as_array().expect("saved views");
    assert!(!views.is_empty());
    assert!(views.iter().any(|view| view["id"] == first_view));
    assert!(views.iter().all(|view| view["id"] != second_view));
    let query = serde_json::to_string(&PrQuery::State(PrQueryState::Open)).expect("query payload");
    let (preview_exit, preview) = json_command(
        &data_dir,
        &["pr", "view", "preview", "--provider-account-id", &first, "--query", &query],
    );
    assert_eq!(preview_exit, 0, "{preview}");
    assert_eq!(preview["result"]["matched"], 0);
    let (matches_exit, matches) = json_command(
        &data_dir,
        &["pr", "view", "matches", "--provider-account-id", &first, "--query", &query],
    );
    assert_eq!(matches_exit, 0, "{matches}");
    assert_eq!(matches["result"]["rows"].as_array().expect("view matches").len(), 0);
    let mut argv = vec![
        OsString::from("pr"),
        OsString::from("view"),
        OsString::from("reorder"),
        OsString::from("--provider-account-id"),
        OsString::from(first.as_str()),
    ];
    for view in views.iter().rev() {
        argv.push(OsString::from("--ordered-id"));
        argv.push(OsString::from(view["id"].as_str().expect("saved view id")));
    }
    let reordered = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--json")
        .args(&argv)
        .env("GITVANE_DATA_DIR", &data_dir)
        .output()
        .expect("reorder output");
    assert_eq!(reordered.status.code(), Some(0), "{}", String::from_utf8_lossy(&reordered.stdout));
    let (relisted_exit, relisted) =
        json_command(&data_dir, &["pr", "view", "list", "--provider-account-id", &first]);
    assert_eq!(relisted_exit, 0, "{relisted}");
    let ordered = relisted["result"]["views"].as_array().expect("reordered views");
    assert_eq!(ordered.len(), views.len());
    assert_eq!(
        ordered.first().expect("first ordered")["id"],
        views.last().expect("last original")["id"]
    );
    let (foreign_exit, foreign) = json_command(
        &data_dir,
        &["pr", "view", "delete", "--provider-account-id", &second, "--view-id", first_view],
    );
    assert_ne!(foreign_exit, 0, "{foreign}");
    let (still_exit, still_list) =
        json_command(&data_dir, &["pr", "view", "list", "--provider-account-id", &first]);
    assert_eq!(still_exit, 0);
    assert!(
        still_list["result"]["views"]
            .as_array()
            .expect("saved views")
            .iter()
            .any(|view| view["id"] == first_view)
    );
}

#[test]
fn two_account_inbox_pages_keep_account_statuses_isolated() {
    let directory = tempfile::tempdir().expect("directory");
    let sql = store::open_app_sql_store(&directory.path().join("app")).expect("store");
    let first = account(&sql, ACCOUNT_ONE);
    let second = account(&sql, ACCOUNT_TWO);
    assert_ne!(first, second);
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let request = PrInboxListRequest {
        bucket: PrInboxBucket::Authored,
        filter: PrInboxFilter { query: None, include_drafts: true },
        limit: 1,
        provider_account_id: None,
        connection_id: None,
        state: PrQueryState::Open,
    };
    let first_page = runtime
        .block_on(gitvane_core::pull_request_inbox::list_pull_request_inbox_with(
            &sql,
            &[gitvane_core::provider_service::InboxAccountId {
                connection_id: ACCOUNT_ONE.to_owned(),
                provider_account_id: RecordId::parse(&first).expect("first account id"),
            }],
            &[],
            request.clone(),
            &providers::contract::time::SystemClock,
        ))
        .expect("first inbox page");
    let second_page = runtime
        .block_on(gitvane_core::pull_request_inbox::list_pull_request_inbox_with(
            &sql,
            &[gitvane_core::provider_service::InboxAccountId {
                connection_id: ACCOUNT_TWO.to_owned(),
                provider_account_id: RecordId::parse(&second).expect("second account id"),
            }],
            &[],
            request,
            &providers::contract::time::SystemClock,
        ))
        .expect("second inbox page");
    assert_eq!(first_page.accounts.len(), gitvane_core::pull_request_inbox::PR_INBOX_BUCKETS.len());
    assert_eq!(
        second_page.accounts.len(),
        gitvane_core::pull_request_inbox::PR_INBOX_BUCKETS.len()
    );
    assert!(first_page.accounts.iter().all(|status| {
        status.provider_account_id.as_deref() == Some(first.as_str())
            && status.connection_id == ACCOUNT_ONE
    }));
    assert!(second_page.accounts.iter().all(|status| {
        status.provider_account_id.as_deref() == Some(second.as_str())
            && status.connection_id == ACCOUNT_TWO
    }));
}

#[test]
fn repository_link_reports_two_account_ambiguity_in_json() {
    let fixture = crate::common::repository();
    fixture.repo.remote("origin", "https://github.com/owner/repo.git").expect("origin remote");
    let data_dir = fixture.temp.path().join("app");
    let sql = store::open_app_sql_store(&data_dir).expect("store");
    let first = account(&sql, ACCOUNT_ONE);
    let second = account(&sql, ACCOUNT_TWO);
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    for (id, remote_account, remote_id) in
        [(&first, ACCOUNT_ONE, "remote-one"), (&second, ACCOUNT_TWO, "remote-two")]
    {
        let registered = runtime
            .block_on(
                sql.register_pull_request_cache(store::PullRequestCacheRegistration {
                    provider_kind: StoredProviderKind::GitHub,
                    deployment: StoredDeployment::Cloud,
                    host: ProviderHost::parse(PROVIDER_HOST).expect("provider host"),
                    origin: PROVIDER_ORIGIN.to_owned(),
                    remote_account_id: remote_account.to_owned(),
                    credential_reference: CredentialReference::parse(&format!(
                        "keychain:{PROVIDER_HOST}/{remote_account}"
                    ))
                    .expect("credential reference"),
                    login: Some(remote_account.to_owned()),
                    remote_repository_id: remote_id.to_owned(),
                    display_name: "owner/repo".to_owned(),
                    full_path: "owner/repo".to_owned(),
                }),
            )
            .expect("provider repository");
        assert_eq!(registered.account.id.as_str(), id);
    }
    close_gui_owner(&sql, &data_dir);
    drop(sql);
    let repository = fixture.path.to_str().expect("repository path");
    let (exit, link) = json_command(&data_dir, &["pr", "link", "resolve", "--repo", repository]);
    assert_eq!(exit, 0, "{link}");
    assert_eq!(link["result"]["resolution"]["kind"], "ambiguous");
    let candidates =
        link["result"]["resolution"]["candidates"].as_array().expect("ambiguous candidates");
    assert_eq!(candidates.len(), 2);
    assert!(
        candidates
            .iter()
            .any(|candidate| candidate["providerAccountId"].as_str() == Some(first.as_str()))
    );
    assert!(
        candidates
            .iter()
            .any(|candidate| candidate["providerAccountId"].as_str() == Some(second.as_str()))
    );
}

#[test]
fn local_link_lookup_reports_typed_unavailable_state() {
    let fixture = crate::common::repository();
    let data_dir = fixture.temp.path().join("app");
    let sql = store::open_app_sql_store(&data_dir).expect("store");
    close_gui_owner(&sql, &data_dir);
    drop(sql);
    let repository = fixture.path.to_str().expect("repository path");
    let missing = RecordId::generate().expect("missing repository id");
    let (exit, result) = json_command(
        &data_dir,
        &["pr", "link", "local", "--local-repository-id", missing.as_str(), "--repo", repository],
    );
    assert_eq!(exit, 0, "{result}");
    assert_eq!(result["result"]["kind"], "unavailable");
    assert_eq!(result["result"]["reason"], "local repository is not recorded");
    let (remote_exit, remote) = json_command(
        &data_dir,
        &["pr", "link", "local", "--remote-url", "https://github.com/owner/repo.git"],
    );
    assert_eq!(remote_exit, 0, "{remote}");
    assert_eq!(remote["result"]["kind"], "unconnectedHost");
}

#[test]
fn local_link_lookup_uses_stored_repository_outside_selected_checkout() {
    let linked = crate::common::repository();
    let selected = crate::common::repository();
    let data_dir = linked.temp.path().join("app");
    let sql = store::open_app_sql_store(&data_dir).expect("store");
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let registered = runtime
        .block_on(
            sql.register_pull_request_cache(store::PullRequestCacheRegistration {
                provider_kind: StoredProviderKind::GitHub,
                deployment: StoredDeployment::Cloud,
                host: ProviderHost::parse(PROVIDER_HOST).expect("provider host"),
                origin: PROVIDER_ORIGIN.to_owned(),
                remote_account_id: ACCOUNT_ONE.to_owned(),
                credential_reference: CredentialReference::parse("keychain:github.com/one")
                    .expect("credential reference"),
                login: Some(ACCOUNT_ONE.to_owned()),
                remote_repository_id: "linked-repository".to_owned(),
                display_name: "linked".to_owned(),
                full_path: "owner/linked".to_owned(),
            }),
        )
        .expect("registered provider repository");
    let git_dir = linked.repo.path().to_str().expect("git directory");
    let provider_account_id = registered.account.id.as_str().to_owned();
    runtime
        .block_on(gitvane_core::repository_provider_links::persist_forward_link(
            &sql,
            git_dir.to_owned(),
            registered.repository,
            shared_types::LinkedProviderRepository {
                provider_account_id,
                host: PROVIDER_HOST.to_owned(),
                full_path: "owner/linked".to_owned(),
            },
        ))
        .expect("linked repository");
    let repository = runtime
        .block_on(sql.find_repository_by_canonical_git_dir(
            store::LocalDirectoryPath::parse(git_dir).expect("stored git directory"),
        ))
        .expect("repository lookup")
        .expect("stored repository");
    close_gui_owner(&sql, &data_dir);
    drop(sql);

    let (exit, result) = json_command(
        &data_dir,
        &[
            "pr",
            "link",
            "local",
            "--local-repository-id",
            repository.id.as_str(),
            "--repo",
            selected.path.to_str().expect("selected repository path"),
        ],
    );
    assert_eq!(exit, 0, "{result}");
    assert_eq!(result["result"]["kind"], "resolved");
    assert_eq!(result["result"]["repoPath"], linked.path.to_str().expect("linked path"));
}

#[test]
fn link_resolve_reports_unavailable_for_missing_repository_and_remote_session() {
    let directory = tempfile::tempdir().expect("directory");
    let data_dir = directory.path().join("app");
    let missing_repository = directory.path().join("missing-repository");
    let (local_exit, local) = json_command(
        &data_dir,
        &["pr", "link", "resolve", "--repo", missing_repository.to_str().expect("path")],
    );
    assert_eq!(local_exit, 0, "{local}");
    assert_eq!(local["result"]["resolution"]["kind"], "unavailable");

    let missing_session = directory.path().join("missing-session");
    let (remote_exit, remote) = json_command(
        &data_dir,
        &[
            "pr",
            "link",
            "resolve",
            "--remote",
            missing_session.to_str().expect("session path"),
            "--grant",
            "repository",
        ],
    );
    assert_eq!(remote_exit, 0, "{remote}");
    assert_eq!(remote["result"]["resolution"]["kind"], "unavailable");
}

type FakeFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, shared_errors::Error>> + Send + 'a>>;

struct ScriptedInboxSource {
    scope: providers::contract::identity::AccountScope,
    pages:
        Mutex<HashMap<PrInboxBucket, VecDeque<providers::contract::inbox::PullRequestInboxPage>>>,
    signal: providers::transport::conditional::InboxSignalPoll,
    polls: Arc<AtomicUsize>,
    committed: AtomicUsize,
    cursors: Mutex<Vec<Option<String>>>,
    poll_hold: Option<Arc<PollHold>>,
}

impl ScriptedInboxSource {
    fn new(remote_account: &str, signal: providers::contract::inbox::InboxSignal) -> Self {
        let instance = providers::contract::identity::ProviderInstance::new(
            providers::contract::identity::ProviderKind::GitHub,
            providers::contract::identity::Deployment::Cloud,
            providers::transport::origin::InstanceOrigin::parse("https://api.github.com")
                .expect("API origin"),
            providers::transport::origin::InstanceOrigin::parse("https://github.com")
                .expect("web origin"),
        );
        let scope = providers::contract::identity::AccountScope::new(
            instance,
            providers::contract::identity::AccountId::new(remote_account).expect("account id"),
        );
        let validator = shared_types::pull_request_inbox::ConditionalValidatorRecord::new(
            scope.id(),
            format!("https://api.github.com/{remote_account}/notifications"),
            Some("\"fixture-etag\"".to_owned()),
            None,
            1_700_000_000,
        )
        .expect("validator");
        Self {
            scope,
            pages: Mutex::new(HashMap::new()),
            signal: providers::transport::conditional::InboxSignalPoll {
                signal,
                pending: vec![providers::transport::conditional::ValidatorCapture::Stored(
                    Box::new(validator),
                )],
            },
            polls: Arc::new(AtomicUsize::new(0)),
            committed: AtomicUsize::new(0),
            cursors: Mutex::new(Vec::new()),
            poll_hold: None,
        }
    }

    fn page(
        &self,
        bucket: PrInboxBucket,
        number: u32,
        next: Option<&str>,
    ) -> providers::contract::inbox::PullRequestInboxPage {
        let item = providers::contract::inbox::PullRequestInboxItem {
            repository: providers::contract::inbox::InboxRepositoryRef::parse(
                u64::from(number),
                &format!("owner/repo-{number}"),
            )
            .expect("repository"),
            item: providers::contract::sync::PullRequestSyncItem {
                full_database_id: providers::contract::sync::FullDatabaseId::parse(
                    &serde_json::json!(number),
                )
                .expect("request id"),
                number,
                title: format!("Pull request {number}"),
                state: providers::contract::sync::PullRequestSyncState::Open,
                head_oid: "a".repeat(40),
                base_oid: Some("b".repeat(40)),
                author: Some("reviewer".to_owned()),
                review_decision: None,
                labels: Vec::new(),
                reviewers: None,
                facts: Default::default(),
                updated_at: providers::contract::time::Timestamp::from_epoch_seconds(1_700_000_000)
                    .expect("update time"),

                display: Default::default(),
            },
            is_draft: false,
        };
        let next = next.map(|cursor| {
            providers::contract::inbox::PullRequestInboxCursor::next(
                &self.scope,
                bucket,
                PrInboxStateScope::Open,
                cursor,
            )
            .expect("next cursor")
        });
        providers::contract::inbox::PullRequestInboxPage::new(
            vec![item],
            next,
            providers::transport::pagination::RateLimit::default(),
        )
        .expect("inbox page")
    }

    fn script_recent_pages(&self) {
        for bucket in [PrInboxBucket::Authored, PrInboxBucket::ReviewRequested] {
            self.script(
                bucket,
                providers::contract::inbox::PullRequestInboxPage::new(
                    Vec::new(),
                    None,
                    providers::transport::pagination::RateLimit::default(),
                )
                .expect("recent page"),
            );
        }
    }

    fn script(
        &self,
        bucket: PrInboxBucket,
        page: providers::contract::inbox::PullRequestInboxPage,
    ) {
        self.pages.lock().expect("page lock").entry(bucket).or_default().push_back(page);
    }
}

impl gitvane_core::pull_request_teams::TeamMembershipSource for ScriptedInboxSource {
    fn viewer_teams(&self) -> FakeFuture<'_, shared_types::ViewerTeamsOutcome> {
        Box::pin(async {
            Ok(shared_types::ViewerTeamsOutcome::Available(shared_types::ViewerTeams::none()))
        })
    }
}

impl gitvane_core::pull_request_inbox::PullRequestInboxSource for ScriptedInboxSource {
    fn scope(&self) -> &providers::contract::identity::AccountScope {
        &self.scope
    }

    fn fetch_page(
        &self,
        bucket: PrInboxBucket,
        cursor: providers::contract::inbox::PullRequestInboxCursor,
    ) -> FakeFuture<
        '_,
        providers::contract::capability::CapabilityOutcome<
            providers::contract::inbox::PullRequestInboxPage,
        >,
    > {
        self.cursors.lock().expect("cursor lock").push(cursor.checkpoint().map(str::to_owned));
        let page =
            self.pages.lock().expect("page lock").get_mut(&bucket).and_then(VecDeque::pop_front);
        Box::pin(async move {
            let page = page.expect("scripted page");
            Ok(providers::contract::capability::CapabilityOutcome::Available(page))
        })
    }

    fn forget_cached_pages(&self) -> FakeFuture<'_, ()> {
        Box::pin(async { Ok(()) })
    }

    fn poll_signal(&self) -> FakeFuture<'_, providers::transport::conditional::InboxSignalPoll> {
        self.polls.fetch_add(1, Ordering::SeqCst);
        let signal = self.signal.clone();
        let hold = self.poll_hold.clone();
        Box::pin(async move {
            if let Some(hold) = hold {
                hold.started.notify_one();
                hold.release.notified().await;
            }
            Ok(signal)
        })
    }

    fn commit_signal(
        &self,
        _pending: &[providers::transport::conditional::ValidatorCapture],
    ) -> Result<(), shared_errors::Error> {
        self.committed.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

struct NoopInboxSink;

impl gitvane_core::pull_request_inbox::PrInboxChangeSink for NoopInboxSink {
    fn inbox_changed(
        &self,
        _event: shared_types::pull_request_inbox::PrInboxChangedEvent,
    ) -> Result<(), shared_errors::Error> {
        Ok(())
    }
}

#[cfg(unix)]
#[tokio::test]
async fn poll_schedule_survives_a_new_store_and_gate() {
    let directory = tempfile::tempdir().expect("directory");
    let data_dir = directory.path().join("app");
    let sql = store::open_app_sql_store(&data_dir).expect("store");
    let id = account_async(&sql, ACCOUNT_ONE).await;
    let source = ScriptedInboxSource::new(
        ACCOUNT_ONE,
        providers::contract::inbox::InboxSignal::Unchanged {
            poll_interval: Some(std::time::Duration::from_secs(PROVIDER_POLL_INTERVAL_SECONDS)),
        },
    );
    for bucket in [PrInboxBucket::Authored, PrInboxBucket::ReviewRequested] {
        source.script(
            bucket,
            providers::contract::inbox::PullRequestInboxPage::new(
                Vec::new(),
                None,
                providers::transport::pagination::RateLimit::default(),
            )
            .expect("empty page"),
        );
    }
    source.script_recent_pages();
    let accounts = [gitvane_core::pull_request_inbox::InboxAccount {
        id: gitvane_core::provider_service::InboxAccountId {
            connection_id: ACCOUNT_ONE.to_owned(),
            provider_account_id: RecordId::parse(&id).expect("account id"),
        },
        source: Ok(source),
    }];
    let first = gitvane_core::pull_request_inbox::poll_pull_request_inbox_with(
        &sql,
        &Default::default(),
        &accounts,
        &NoopInboxSink,
        &providers::contract::time::SystemClock,
    )
    .await
    .expect("first poll");
    assert!(
        first.next_poll_after_seconds > gitvane_core::pull_request_inbox::MIN_PR_INBOX_POLL_SECONDS
    );
    assert_eq!(first.account_poll_intervals.len(), accounts.len());
    assert_eq!(first.account_poll_intervals[0].connection_id, ACCOUNT_ONE);
    assert_eq!(first.account_poll_intervals[0].seconds, PROVIDER_POLL_INTERVAL_SECONDS as u32);
    assert_eq!(accounts[0].source.as_ref().expect("source").polls.load(Ordering::SeqCst), 1);
    assert!(!gui_owner_lock_is_free(&data_dir));
    assert!(matches!(
        store::open_app_sql_store(&data_dir),
        Err(shared_errors::Error::AgentBus {
            reason: shared_errors::AgentBusRejection::GuiOwnerBusy
        })
    ));
    sql.close().await.expect("close GUI owner");
    assert!(gui_owner_lock_is_free(&data_dir));
    let reopened = store::open_app_sql_store(&data_dir).expect("reopened store");
    drop(sql);
    let repeated = gitvane_core::pull_request_inbox::poll_pull_request_inbox_with(
        &reopened,
        &Default::default(),
        &accounts,
        &NoopInboxSink,
        &providers::contract::time::SystemClock,
    )
    .await
    .expect("repeated poll");
    assert!(!repeated.changed);
    assert!(repeated.account_poll_intervals.is_empty());
    assert!(repeated.changed_connection_ids.is_empty());
    assert!(repeated.changed_repositories.is_empty());
    assert!(
        repeated.next_poll_after_seconds
            > gitvane_core::pull_request_inbox::MIN_PR_INBOX_POLL_SECONDS
    );
    assert_eq!(accounts[0].source.as_ref().expect("source").polls.load(Ordering::SeqCst), 1);
    assert!(!gui_owner_lock_is_free(&data_dir));
    drop(reopened);
    assert!(gui_owner_lock_is_free(&data_dir));
    let final_reopen = store::open_app_sql_store(&data_dir).expect("post-drop reopened store");
    drop(final_reopen);
    assert!(gui_owner_lock_is_free(&data_dir));
}

#[cfg(unix)]
#[tokio::test]
async fn peer_poll_cannot_reclaim_an_account_during_a_long_gui_poll() {
    let directory = tempfile::tempdir().expect("directory");
    let gui = Arc::new(store::open_app_sql_store(directory.path()).expect("gui store"));
    let peer = Arc::new(store::open_peer_sql_store(directory.path()).expect("peer store"));
    let account = RecordId::parse(&account_async(&gui, ACCOUNT_ONE).await).expect("account id");
    let clock = Arc::new(TestClock(AtomicI64::new(LONG_POLL_START_SECONDS)));
    let hold = Arc::new(PollHold { started: Notify::new(), release: Notify::new() });
    let mut gui_source = ScriptedInboxSource::new(
        ACCOUNT_ONE,
        providers::contract::inbox::InboxSignal::Changed { poll_interval: None },
    );
    gui_source.poll_hold = Some(Arc::clone(&hold));
    for bucket in [PrInboxBucket::Authored, PrInboxBucket::ReviewRequested] {
        gui_source.script(
            bucket,
            providers::contract::inbox::PullRequestInboxPage::new(
                Vec::new(),
                None,
                providers::transport::pagination::RateLimit::default(),
            )
            .expect("empty page"),
        );
    }
    gui_source.script_recent_pages();
    let peer_source = ScriptedInboxSource::new(
        ACCOUNT_ONE,
        providers::contract::inbox::InboxSignal::Changed { poll_interval: None },
    );
    let peer_polls = Arc::clone(&peer_source.polls);
    let gui_account = account.clone();
    let gui_clock = Arc::clone(&clock);
    let first = tokio::spawn(async move {
        let accounts = [gitvane_core::pull_request_inbox::InboxAccount {
            id: gitvane_core::provider_service::InboxAccountId {
                connection_id: ACCOUNT_ONE.to_owned(),
                provider_account_id: gui_account,
            },
            source: Ok(gui_source),
        }];
        gitvane_core::pull_request_inbox::poll_pull_request_inbox_with(
            &gui,
            &Default::default(),
            &accounts,
            &NoopInboxSink,
            gui_clock.as_ref(),
        )
        .await
    });
    hold.started.notified().await;
    clock.0.store(LONG_POLL_START_SECONDS + LONG_POLL_ELAPSED_SECONDS, Ordering::SeqCst);
    let peer_clock = Arc::clone(&clock);
    let peer_started = Arc::new(Notify::new());
    let peer_start = Arc::clone(&peer_started);
    let second = tokio::spawn(async move {
        peer_start.notify_one();
        let accounts = [gitvane_core::pull_request_inbox::InboxAccount {
            id: gitvane_core::provider_service::InboxAccountId {
                connection_id: ACCOUNT_ONE.to_owned(),
                provider_account_id: account,
            },
            source: Ok(peer_source),
        }];
        gitvane_core::pull_request_inbox::poll_pull_request_inbox_with(
            &peer,
            &Default::default(),
            &accounts,
            &NoopInboxSink,
            peer_clock.as_ref(),
        )
        .await
    });
    peer_started.notified().await;
    tokio::time::sleep(std::time::Duration::from_millis(LONG_POLL_CONTENTION_WAIT_MS)).await;
    assert_eq!(peer_polls.load(Ordering::SeqCst), 0);
    hold.release.notify_one();
    first.await.expect("gui task").expect("gui poll");
    second.await.expect("peer task").expect("peer poll");
    assert_eq!(peer_polls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn two_account_paged_sweep_and_poll_keep_validators_isolated() {
    let directory = tempfile::tempdir().expect("directory");
    let sql = store::open_app_sql_store(&directory.path().join("app")).expect("store");
    let first = account_async(&sql, ACCOUNT_ONE).await;
    let second = account_async(&sql, ACCOUNT_TWO).await;
    let first_source = ScriptedInboxSource::new(
        ACCOUNT_ONE,
        providers::contract::inbox::InboxSignal::Changed { poll_interval: None },
    );
    let second_source = ScriptedInboxSource::new(
        ACCOUNT_TWO,
        providers::contract::inbox::InboxSignal::Unchanged { poll_interval: None },
    );
    first_source.script(
        PrInboxBucket::Authored,
        first_source.page(PrInboxBucket::Authored, 1, Some("second-page")),
    );
    first_source
        .script(PrInboxBucket::Authored, first_source.page(PrInboxBucket::Authored, 2, None));
    second_source
        .script(PrInboxBucket::Authored, second_source.page(PrInboxBucket::Authored, 3, None));
    for source in [&first_source, &second_source] {
        source.script(
            PrInboxBucket::ReviewRequested,
            providers::contract::inbox::PullRequestInboxPage::new(
                Vec::new(),
                None,
                providers::transport::pagination::RateLimit::default(),
            )
            .expect("review page"),
        );
    }
    first_source.script(
        PrInboxBucket::Authored,
        providers::contract::inbox::PullRequestInboxPage::new(
            Vec::new(),
            None,
            providers::transport::pagination::RateLimit::default(),
        )
        .expect("poll page"),
    );
    first_source.script(
        PrInboxBucket::ReviewRequested,
        providers::contract::inbox::PullRequestInboxPage::new(
            Vec::new(),
            None,
            providers::transport::pagination::RateLimit::default(),
        )
        .expect("poll review page"),
    );
    first_source.script_recent_pages();
    second_source.script_recent_pages();
    let first_scope = first_source.scope.clone();
    let second_scope = second_source.scope.clone();
    let accounts = vec![
        gitvane_core::pull_request_inbox::InboxAccount {
            id: gitvane_core::provider_service::InboxAccountId {
                connection_id: ACCOUNT_ONE.to_owned(),
                provider_account_id: RecordId::parse(&first).expect("first id"),
            },
            source: Ok(first_source),
        },
        gitvane_core::pull_request_inbox::InboxAccount {
            id: gitvane_core::provider_service::InboxAccountId {
                connection_id: ACCOUNT_TWO.to_owned(),
                provider_account_id: RecordId::parse(&second).expect("second id"),
            },
            source: Ok(second_source),
        },
    ];
    let gate = gitvane_core::pull_request_inbox::PullRequestInboxGate::default();
    let swept = gitvane_core::pull_request_inbox::sweep_pull_request_inbox_with(
        &sql,
        &gate,
        &accounts,
        &[],
        &providers::contract::time::SystemClock,
    )
    .await
    .expect("paged sweep");
    assert!(swept.changed);
    assert_eq!(swept.accounts.len(), 4);
    let connected = accounts.iter().map(|account| account.id.clone()).collect::<Vec<_>>();
    let page = gitvane_core::pull_request_inbox::list_pull_request_inbox_with(
        &sql,
        &connected,
        &[],
        PrInboxListRequest {
            bucket: PrInboxBucket::Authored,
            filter: PrInboxFilter { query: None, include_drafts: true },
            limit: 1,
            provider_account_id: None,
            connection_id: None,
            state: PrQueryState::Open,
        },
        &providers::contract::time::SystemClock,
    )
    .await
    .expect("bounded inbox page");
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.authored_count, 3);
    assert!(page.truncated);
    assert!(gitvane_cli::views::pr_inbox(&page).contains("Pull request"));
    let first_cursors =
        accounts[0].source.as_ref().expect("first source").cursors.lock().expect("cursors").clone();
    assert_eq!(first_cursors[0], None);
    assert_eq!(first_cursors[1].as_deref(), Some("second-page"));
    let polled = gitvane_core::pull_request_inbox::poll_pull_request_inbox_with(
        &sql,
        &gate,
        &accounts,
        &NoopInboxSink,
        &providers::contract::time::SystemClock,
    )
    .await
    .expect("poll");
    assert!(polled.changed);
    assert_eq!(
        accounts[0].source.as_ref().expect("first source").committed.load(Ordering::SeqCst),
        1
    );
    assert_eq!(
        accounts[1].source.as_ref().expect("second source").committed.load(Ordering::SeqCst),
        0
    );
    assert_eq!(
        sql.load_conditional_validators(first_scope.id()).await.expect("first validators").len(),
        1
    );
    assert_eq!(
        sql.load_conditional_validators(second_scope.id()).await.expect("second validators").len(),
        0
    );
}

#[tokio::test]
async fn stale_inbox_cursor_does_not_commit_or_persist_signal_validator() {
    let directory = tempfile::tempdir().expect("directory");
    let sql = store::open_app_sql_store(&directory.path().join("app")).expect("store");
    let account_id = account_async(&sql, ACCOUNT_ONE).await;
    let source = ScriptedInboxSource::new(
        ACCOUNT_ONE,
        providers::contract::inbox::InboxSignal::Changed { poll_interval: None },
    );
    let foreign = ScriptedInboxSource::new(
        ACCOUNT_TWO,
        providers::contract::inbox::InboxSignal::Unchanged { poll_interval: None },
    );
    let stale = providers::contract::inbox::PullRequestInboxCursor::next(
        &foreign.scope,
        PrInboxBucket::Authored,
        PrInboxStateScope::Open,
        "foreign-page",
    )
    .expect("foreign cursor");
    source.script(
        PrInboxBucket::Authored,
        providers::contract::inbox::PullRequestInboxPage::new(
            Vec::new(),
            Some(stale),
            providers::transport::pagination::RateLimit::default(),
        )
        .expect("stale page"),
    );
    source.script(
        PrInboxBucket::ReviewRequested,
        providers::contract::inbox::PullRequestInboxPage::new(
            Vec::new(),
            None,
            providers::transport::pagination::RateLimit::default(),
        )
        .expect("review page"),
    );
    source.script_recent_pages();
    let scope_id = source.scope.id();
    let accounts = vec![gitvane_core::pull_request_inbox::InboxAccount {
        id: gitvane_core::provider_service::InboxAccountId {
            connection_id: ACCOUNT_ONE.to_owned(),
            provider_account_id: RecordId::parse(&account_id).expect("account id"),
        },
        source: Ok(source),
    }];
    let gate = gitvane_core::pull_request_inbox::PullRequestInboxGate::default();
    gitvane_core::pull_request_inbox::poll_pull_request_inbox_with(
        &sql,
        &gate,
        &accounts,
        &NoopInboxSink,
        &providers::contract::time::SystemClock,
    )
    .await
    .expect("poll with stale cursor");
    assert_eq!(accounts[0].source.as_ref().expect("source").committed.load(Ordering::SeqCst), 0);
    assert_eq!(sql.load_conditional_validators(scope_id).await.expect("validators").len(), 0);
}

fn searched(data_dir: &Path, arguments: &[&str]) -> Vec<(String, i64)> {
    let mut command = vec!["pr", "search"];
    command.extend_from_slice(arguments);
    let (exit, reply) = json_command(data_dir, &command);
    assert_eq!(exit, 0, "{reply}");
    assert_eq!(reply["command"], "pr.search");
    assert_eq!(reply["result"]["truncated"], false);
    let mut rows: Vec<(String, i64)> = reply["result"]["rows"]
        .as_array()
        .expect("search rows")
        .iter()
        .map(|row| {
            (
                row["repositoryFullPath"].as_str().expect("repository path").to_owned(),
                row["pullRequest"]["number"].as_i64().expect("number"),
            )
        })
        .collect();
    rows.sort();
    rows
}

#[test]
fn pr_search_spans_accounts_and_honors_account_and_query() {
    let directory = tempfile::tempdir().expect("data directory");
    let data_dir = directory.path().join("app");
    let sql = store::open_app_sql_store(&data_dir).expect("store");
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let seeded = [
        (
            ACCOUNT_ONE,
            "101",
            "acme/alpha",
            vec![(1, store::PullRequestState::Open), (2, store::PullRequestState::Merged)],
        ),
        (ACCOUNT_TWO, "102", "acme/beta", vec![(3, store::PullRequestState::Open)]),
    ];
    let accounts: Vec<String> = seeded
        .into_iter()
        .map(|(account, remote_id, full_path, pull_requests)| {
            runtime.block_on(async {
                let registered = sql
                    .register_pull_request_cache(crate::common::github_cache_registration(
                        account, remote_id, full_path,
                    ))
                    .await
                    .expect("provider repository");
                let observations = pull_requests
                    .into_iter()
                    .map(|(number, state)| {
                        crate::common::pull_request_observation(
                            number,
                            state,
                            'a',
                            Default::default(),
                        )
                    })
                    .collect();
                crate::common::ingest_pull_requests(&sql, &registered, observations, 10).await;
                registered.account.id.as_str().to_owned()
            })
        })
        .collect();
    assert_eq!(accounts.len(), 2);
    close_gui_owner(&sql, &data_dir);
    drop(sql);

    let open = serde_json::to_string(&PrQuery::State(PrQueryState::Open)).expect("open query");
    let merged =
        serde_json::to_string(&PrQuery::State(PrQueryState::Merged)).expect("merged query");
    let alpha_open = ("acme/alpha".to_owned(), 1);
    let alpha_merged = ("acme/alpha".to_owned(), 2);
    let beta_open = ("acme/beta".to_owned(), 3);

    assert_eq!(searched(&data_dir, &["--query", &open]), [alpha_open.clone(), beta_open.clone()]);
    assert_eq!(
        searched(&data_dir, &["--provider-account-id", &accounts[0], "--query", &open]),
        [alpha_open]
    );
    assert_eq!(
        searched(&data_dir, &["--provider-account-id", &accounts[1], "--query", &open]),
        [beta_open]
    );
    assert_eq!(searched(&data_dir, &["--query", &merged]), [alpha_merged]);

    let unknown = RecordId::generate().expect("unknown account id");
    let (exit, refused) = json_command(
        &data_dir,
        &["pr", "search", "--provider-account-id", unknown.as_str(), "--query", &open],
    );
    assert_ne!(exit, 0, "{refused}");
    assert_eq!(refused["status"], "failure", "{refused}");
}
