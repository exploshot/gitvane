#[path = "../../store/tests/support/record_seed.rs"]
mod record_seed;
use record_seed::SeedStore;

use crate::common;

use std::sync::Arc;

use clap::Parser;
use gitvane_cli::commands::pr::bind_review_tab_repository;
use gitvane_cli::{Cli, Reply};
use gitvane_core::review_drafts::ConnectedAccountIdentity;
use providers::transport::origin::InstanceOrigin;
use serde_json::json;
use shared_errors::ErrorClass;
use shared_types::provider::{
    ProviderAccount, ProviderDeployment, ProviderKind, ProviderProfile, ProviderTokenKind,
};
use std::path::Path;
use std::process::Command;
use workspace_runtime::repository_scope::repository_identity_from_directory;

const CONNECTION_ID: &str = "github|https://api.github.com:443|12345";
const REMOTE_ID: &str = "fixture-remote";
const MISMATCH_REMOTE_ID: &str = "different-remote";
const HOST: &str = "github.com";
const ORIGIN: &str = "https://github.com";
const ACCOUNT_ID: &str = "12345";
const FULL_PATH: &str = "owner/repository";
const REMOTE_URL: &str = "git@github.com:owner/repository.git";

async fn close_gui_owner(sql: &store::SqlStore, data_dir: &Path) {
    sql.close().await.expect("close GUI owner");
    #[cfg(unix)]
    assert!(crate::common::gui_owner_lock_is_free(data_dir));
    let probe = store::open_app_sql_store(data_dir).expect("GUI owner released");
    probe.close().await.expect("close GUI owner probe");
    drop(probe);
}

fn identity() -> ConnectedAccountIdentity {
    ConnectedAccountIdentity {
        provider_kind: store::StoredProviderKind::GitHub,
        deployment: store::StoredDeployment::Cloud,
        host: store::ProviderHost::parse(HOST).expect("provider host"),
        origin: InstanceOrigin::parse(ORIGIN).expect("provider origin"),
        remote_account_id: ACCOUNT_ID.to_owned(),
    }
}

fn persist_profile(sql: &store::SqlStore) {
    let profile = ProviderProfile {
        account: ProviderAccount {
            connection_id: CONNECTION_ID.to_owned(),
            kind: ProviderKind::GitHub,
            deployment: ProviderDeployment::Cloud,
            account_id: ACCOUNT_ID.to_owned(),
            login: ACCOUNT_ID.to_owned(),
            api_origin: "https://api.github.com:443".to_owned(),
            web_origin: "https://github.com:443".to_owned(),
            server_version: None,
        },
        token_kind: ProviderTokenKind::PersonalAccess,
        proxy: None,
        trusted_root_pem: None,
        oauth: None,
    };
    store::put_provider_profile(sql, &profile).expect("persisted provider profile");
}

async fn cache_provider_repository(sql: &store::SqlStore) -> store::RegisteredPullRequestCache {
    sql.register_pull_request_cache(store::PullRequestCacheRegistration {
        credential_reference: store::CredentialReference::parse("keychain:fixture")
            .expect("credential reference"),
        ..crate::common::github_cache_registration(ACCOUNT_ID, REMOTE_ID, FULL_PATH)
    })
    .await
    .expect("cached provider repository")
}

fn review_tab_cli(data_dir: &Path, selected: Option<&Path>) -> std::process::Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_gv"));
    command.args(["--json", "pr", "link", "review-tab", CONNECTION_ID, REMOTE_ID]);
    if let Some(selected) = selected {
        command.arg("--repo").arg(selected);
    }
    command
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, data_dir)
        .output()
        .expect("review tab CLI output")
}

#[tokio::test]
async fn review_tab_bind_and_resolve_admit_selected_repository_without_gui_grant() {
    let fixture = common::repository();
    fixture.repo.remote("origin", REMOTE_URL).expect("matching remote");
    let sql = Arc::new(
        store::open_app_sql_store(&fixture.temp.path().join("app-data")).expect("SQL store"),
    );
    let registered = cache_provider_repository(&sql).await;
    sql.seed_provider_repository(store::ProviderRepositoryRecord {
        id: store::RecordId::generate().expect("second repository ID"),
        provider_account_id: registered.account.id,
        remote_repository_id: MISMATCH_REMOTE_ID.to_owned(),
        display_name: "owner/other".to_owned(),
        full_path: "owner/other".to_owned(),
    })
    .await
    .expect("second provider repository");
    let path = fixture.path.to_str().expect("repository path");
    let cli = Cli::try_parse_from(["gv", "pr", "link", "bind", path, CONNECTION_ID, REMOTE_ID])
        .expect("bind command shape");
    assert!(matches!(cli.command, gitvane_cli::Command::Pr { .. }));
    Cli::try_parse_from(["gv", "pr", "link", "review-tab", CONNECTION_ID, REMOTE_ID])
        .expect("review tab command shape");
    let selected_cli = Cli::try_parse_from([
        "gv",
        "--repo",
        path,
        "pr",
        "link",
        "review-tab",
        CONNECTION_ID,
        REMOTE_ID,
    ])
    .expect("selected review tab command shape");
    assert_eq!(selected_cli.global.repo.as_deref(), Some(fixture.path.as_path()));
    let local = gitvane_cli::target::Local::open(
        fixture.path.clone(),
        fixture.path.clone(),
        fixture.path.clone(),
        false,
        false,
        None,
    )
    .expect("admitted local repository");
    let identity = identity();
    let wrong_remote = bind_review_tab_repository(
        &sql,
        &local,
        &identity,
        CONNECTION_ID,
        MISMATCH_REMOTE_ID,
        None,
    )
    .await
    .expect_err("nonmatching remote must be refused");
    assert_eq!(wrong_remote.class(), ErrorClass::NotFound);
    assert!(wrong_remote.message().contains("selected local repository does not match"));
    let refused = serde_json::to_value(Reply::failure(&wrong_remote)).expect("failure envelope");
    assert_eq!(refused["class"], "not_found");
    let bound = bind_review_tab_repository(&sql, &local, &identity, CONNECTION_ID, REMOTE_ID, None)
        .await
        .expect("bound review tab repository");
    assert_eq!(bound.text, "review tab repository linked\n");
    assert_eq!(
        serde_json::to_value(Reply::from_output(&bound)).expect("bind reply"),
        json!({"status": "success", "schemaVersion": 1, "command": "pr.link.bind", "result": true})
    );
    let data_dir = fixture.temp.path().join("app-data");
    persist_profile(&sql);
    close_gui_owner(&sql, &data_dir).await;
    drop(sql);
    let ungranted = review_tab_cli(&data_dir, None);
    assert!(!ungranted.status.success());
    let refused: serde_json::Value = serde_json::from_slice(&ungranted.stdout).expect("refusal");
    assert_eq!(refused["class"], "refused");
    let selected = review_tab_cli(&data_dir, Some(&fixture.path));
    assert!(selected.status.success(), "{}", String::from_utf8_lossy(&selected.stdout));
    let selected: serde_json::Value = serde_json::from_slice(&selected.stdout).expect("resolution");
    assert_eq!(selected["result"]["repoPath"], path);
    let sql = store::open_app_sql_store(&data_dir).expect("GUI store");
    let grant_identity =
        repository_identity_from_directory(&fixture.path).expect("repository identity");
    store::record_authorized_repository(
        &sql,
        store::DurableGrantee::Gui,
        grant_identity.as_str(),
        path,
    )
    .expect("GUI repository grant");
    close_gui_owner(&sql, &data_dir).await;
    drop(sql);
    let other = common::repository();
    let wrong_selection = review_tab_cli(&data_dir, Some(&other.path));
    assert!(!wrong_selection.status.success());
    let refused: serde_json::Value =
        serde_json::from_slice(&wrong_selection.stdout).expect("refusal");
    assert_eq!(refused["class"], "refused");
    let resolved = review_tab_cli(&data_dir, None);
    assert!(resolved.status.success(), "{}", String::from_utf8_lossy(&resolved.stdout));
    let reply: serde_json::Value =
        serde_json::from_slice(&resolved.stdout).expect("resolution reply");
    assert_eq!(reply["command"], "pr.link.review-tab");
    assert_eq!(reply["result"]["repoPath"], path);
    assert_eq!(reply["result"]["grantRecoveryCount"], 0);
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn review_tab_legacy_gui_grant_with_changed_inode_requires_regrant() {
    use std::os::unix::fs::MetadataExt;

    let fixture = common::repository();
    fixture.repo.remote("origin", REMOTE_URL).expect("matching remote");
    let sql = Arc::new(
        store::open_app_sql_store(&fixture.temp.path().join("app-data")).expect("SQL store"),
    );
    cache_provider_repository(&sql).await;
    let local = gitvane_cli::target::Local::open(
        fixture.path.clone(),
        fixture.path.clone(),
        fixture.path.clone(),
        false,
        false,
        None,
    )
    .expect("target local repository");
    bind_review_tab_repository(&sql, &local, &identity(), CONNECTION_ID, REMOTE_ID, None)
        .await
        .expect("target link");
    let path = fixture.path.to_str().expect("repository path");
    let inode = fixture.path.metadata().expect("metadata").ino();
    let legacy = format!("directory:{}:{}", u64::MAX, inode.checked_add(1).expect("next inode"));
    store::record_authorized_repository(&sql, store::DurableGrantee::Gui, &legacy, path)
        .expect("stale GUI grant");

    let data_dir = fixture.temp.path().join("app-data");
    persist_profile(&sql);
    close_gui_owner(&sql, &data_dir).await;
    drop(sql);
    let refusal = review_tab_cli(&data_dir, None);
    assert!(!refusal.status.success());
    let reply: serde_json::Value = serde_json::from_slice(&refusal.stdout).expect("refusal reply");
    assert_eq!(reply["code"], "repository_identity_changed");
    assert!(String::from_utf8_lossy(&refusal.stderr).contains("gv repo grant regrant"));
    let sql = store::open_app_sql_store(&data_dir).expect("GUI store");
    let grants = store::load_authorized_repositories(&sql, store::DurableGrantee::Gui)
        .expect("unchanged grants");
    assert_eq!(grants.grants.len(), 1);
    assert_eq!(grants.grants[0].identity, legacy);
}

#[tokio::test]
async fn review_tab_mcp_bind_refuses_to_move_an_unadmitted_provider_link() {
    let owner = common::repository();
    let selected = common::repository();
    owner.repo.remote("origin", REMOTE_URL).expect("owner remote");
    selected.repo.remote("origin", REMOTE_URL).expect("selected remote");
    let sql = Arc::new(
        store::open_app_sql_store(&owner.temp.path().join("app-data")).expect("SQL store"),
    );
    let registered = cache_provider_repository(&sql).await;
    let owner_local = gitvane_cli::target::Local::open(
        owner.path.clone(),
        owner.path.clone(),
        owner.path.clone(),
        false,
        false,
        None,
    )
    .expect("owner local repository");
    let selected_local = gitvane_cli::target::Local::open(
        selected.path.clone(),
        selected.path.clone(),
        selected.path.clone(),
        false,
        false,
        None,
    )
    .expect("selected local repository");
    let identity = identity();
    bind_review_tab_repository(&sql, &owner_local, &identity, CONNECTION_ID, REMOTE_ID, None)
        .await
        .expect("initial owner link");
    let initial = sql
        .find_repository_provider_link_by_provider_repository(registered.repository.id.clone())
        .await
        .expect("initial link query")
        .expect("initial link");
    let selected_common =
        git_engine::repository_identity(selected.path.to_str().expect("selected repository path"))
            .expect("selected common directory");
    let refused = bind_review_tab_repository(
        &sql,
        &selected_local,
        &identity,
        CONNECTION_ID,
        REMOTE_ID,
        Some(&selected_common),
    )
    .await
    .expect_err("MCP must not take another repository's provider link");
    assert_eq!(refused.class(), ErrorClass::Refused);
    let current = sql
        .find_repository_provider_link_by_provider_repository(registered.repository.id)
        .await
        .expect("current link query")
        .expect("current link");
    assert_eq!(current.local_repository_id, initial.local_repository_id);
    assert_eq!(current.id, initial.id);
}

#[tokio::test]
async fn review_tab_cli_dispatch_binds_and_resolves_from_an_unrelated_checkout() {
    let linked = common::repository();
    let unrelated = common::repository();
    linked.repo.remote("origin", REMOTE_URL).expect("linked remote");
    let data_dir = linked.temp.path().join("app-data");
    let sql = store::open_app_sql_store(&data_dir).expect("SQL store");
    persist_profile(&sql);
    cache_provider_repository(&sql).await;
    close_gui_owner(&sql, &data_dir).await;
    drop(sql);
    let path = linked.path.to_str().expect("linked repository path");
    let bind = Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["--json", "pr", "link", "bind", path, CONNECTION_ID, REMOTE_ID])
        .current_dir(&unrelated.path)
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, &data_dir)
        .output()
        .expect("bind CLI output");
    assert_eq!(bind.status.code(), Some(0), "{}", String::from_utf8_lossy(&bind.stderr));
    let bound: serde_json::Value = serde_json::from_slice(&bind.stdout).expect("bind JSON reply");
    assert_eq!(bound["status"], "success");
    assert_eq!(bound["command"], "pr.link.bind");
    assert_eq!(bound["result"], true);
    let sql = store::open_app_sql_store(&data_dir).expect("SQL store for GUI grant");
    let identity = repository_identity_from_directory(&linked.path).expect("repository identity");
    store::record_authorized_repository(&sql, store::DurableGrantee::Gui, identity.as_str(), path)
        .expect("GUI repository grant");
    close_gui_owner(&sql, &data_dir).await;
    drop(sql);
    let review_tab = Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["--json", "pr", "link", "review-tab", CONNECTION_ID, REMOTE_ID])
        .current_dir(&unrelated.path)
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, &data_dir)
        .output()
        .expect("review tab CLI output");
    assert_eq!(
        review_tab.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&review_tab.stderr)
    );
    let resolved: serde_json::Value =
        serde_json::from_slice(&review_tab.stdout).expect("review tab JSON reply");
    assert_eq!(resolved["status"], "success");
    assert_eq!(resolved["command"], "pr.link.review-tab");
    assert_eq!(resolved["result"]["repoPath"], path);
    assert_eq!(resolved["result"]["grantRecoveryCount"], 0);
    let selected = Command::new(env!("CARGO_BIN_EXE_gv"))
        .args([
            "--json",
            "--repo",
            unrelated.path.to_str().expect("unrelated repository path"),
            "pr",
            "link",
            "review-tab",
            CONNECTION_ID,
            REMOTE_ID,
        ])
        .current_dir(&unrelated.path)
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, &data_dir)
        .output()
        .expect("selected review tab CLI output");
    assert!(!selected.status.success());
    let refused: serde_json::Value =
        serde_json::from_slice(&selected.stdout).expect("selected review tab JSON reply");
    assert_eq!(refused["status"], "failure");
    assert_eq!(refused["class"], "refused");
}
