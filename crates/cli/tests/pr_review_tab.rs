use crate::common;

use std::sync::Arc;

use clap::Parser;
use gitvane_cli::commands::pr::{bind_review_tab_repository, resolve_review_tab_repository};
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
        provider_kind: store::StoredProviderKind::GitHub,
        deployment: store::StoredDeployment::Cloud,
        host: store::ProviderHost::parse(HOST).expect("provider host"),
        origin: "https://github.com:443".to_owned(),
        remote_account_id: ACCOUNT_ID.to_owned(),
        credential_reference: store::CredentialReference::parse("keychain:fixture")
            .expect("credential reference"),
        login: Some(ACCOUNT_ID.to_owned()),
        remote_repository_id: REMOTE_ID.to_owned(),
        display_name: FULL_PATH.to_owned(),
        full_path: FULL_PATH.to_owned(),
    })
    .await
    .expect("cached provider repository")
}

#[tokio::test]
async fn review_tab_bind_and_resolve_admit_selected_repository_without_gui_grant() {
    let fixture = common::repository();
    fixture.repo.remote("origin", REMOTE_URL).expect("matching remote");
    let sql = Arc::new(
        store::open_app_sql_store(&fixture.temp.path().join("app-data")).expect("SQL store"),
    );
    let registered = cache_provider_repository(&sql).await;
    sql.upsert_provider_repository(store::ProviderRepositoryRecord {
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
    let ungranted = resolve_review_tab_repository(&sql, &identity, CONNECTION_ID, REMOTE_ID, None)
        .await
        .expect_err("GUI grant required for resolution");
    assert_eq!(ungranted.class(), ErrorClass::Refused);
    let selected = resolve_review_tab_repository(
        &sql,
        &identity,
        CONNECTION_ID,
        REMOTE_ID,
        Some(&fixture.path),
    )
    .await
    .expect("CLI selected repository resolves without GUI grant");
    let selected_reply = serde_json::to_value(Reply::from_output(&selected)).expect("CLI reply");
    assert_eq!(selected_reply["result"]["repoPath"], path);
    let grant_identity =
        repository_identity_from_directory(&fixture.path).expect("repository identity");
    store::record_authorized_repository(
        &sql,
        store::DurableGrantee::Gui,
        grant_identity.as_str(),
        path,
    )
    .expect("GUI repository grant");
    let other = common::repository();
    let wrong_selection =
        resolve_review_tab_repository(&sql, &identity, CONNECTION_ID, REMOTE_ID, Some(&other.path))
            .await
            .expect_err("selected repository narrows GUI grants");
    assert_eq!(wrong_selection.class(), ErrorClass::Refused);
    let resolved = resolve_review_tab_repository(&sql, &identity, CONNECTION_ID, REMOTE_ID, None)
        .await
        .expect("resolved admitted repository");
    assert!(resolved.text.contains(path));
    let reply = serde_json::to_value(Reply::from_output(&resolved)).expect("resolution reply");
    assert_eq!(reply["command"], "pr.link.review-tab");
    assert_eq!(reply["result"]["repoPath"], path);
    assert_eq!(reply["result"]["grantRecoveryCount"], 0);
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn review_tab_rekeys_matching_legacy_gui_grant_through_store_backed_restore() {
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
    let legacy = format!("directory:{}:{inode}", u64::MAX);
    store::record_authorized_repository(&sql, store::DurableGrantee::Gui, &legacy, path)
        .expect("legacy GUI grant");

    let resolved = resolve_review_tab_repository(&sql, &identity(), CONNECTION_ID, REMOTE_ID, None)
        .await
        .expect("legacy grant resolves after rekey");
    let reply = serde_json::to_value(Reply::from_output(&resolved)).expect("resolution reply");
    assert_eq!(reply["result"]["repoPath"], path);
    let live = repository_identity_from_directory(&fixture.path).expect("volume identity");
    let grants = store::load_authorized_repositories(&sql, store::DurableGrantee::Gui)
        .expect("rekeyed grants");
    assert_eq!(grants.grants.len(), 1);
    assert_eq!(grants.grants[0].identity, live.as_str());
    assert_eq!(grants.grants[0].canonical_path, path);

    resolve_review_tab_repository(&sql, &identity(), CONNECTION_ID, REMOTE_ID, None)
        .await
        .expect("rekeyed grant resolves again");
    let grants = store::load_authorized_repositories(&sql, store::DurableGrantee::Gui)
        .expect("stable grants");
    assert_eq!(grants.grants.len(), 1);
    assert_eq!(grants.grants[0].identity, live.as_str());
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

    let refusal = resolve_review_tab_repository(&sql, &identity(), CONNECTION_ID, REMOTE_ID, None)
        .await
        .expect_err("changed inode requires regrant");
    assert_eq!(refusal.code(), "repository_identity_changed");
    assert!(refusal.warning().expect("regrant warning").contains("gv repo grant regrant"));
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
async fn review_tab_selected_resolution_refuses_to_move_an_unadmitted_provider_link() {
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
    bind_review_tab_repository(&sql, &owner_local, &identity(), CONNECTION_ID, REMOTE_ID, None)
        .await
        .expect("initial owner link");
    let initial = sql
        .find_repository_provider_link_by_provider_repository(registered.repository.id.clone())
        .await
        .expect("initial link query")
        .expect("initial link");
    let pull_request_id = store::RecordId::generate().expect("pull request ID");
    let draft_id = store::RecordId::generate().expect("draft ID");
    let head_oid = store::CommitOid::parse(&owner.head.to_string()).expect("head OID");
    sql.upsert_pull_request(store::PullRequestRecord {
        id: pull_request_id.clone(),
        provider_repository_id: registered.repository.id.clone(),
        remote_pull_request_id: "fixture-pull-request".to_owned(),
        number: 1,
        title: "fixture review".to_owned(),
        state: store::PullRequestState::Open,
        head_oid: head_oid.clone(),
        fetched_at: 1,
        base_oid: Some(head_oid.clone()),
        author: None,
        labels: None,
        review_decision: None,
        provider_updated_at: None,
        facts: Default::default(),

        display: Default::default(),
    })
    .await
    .expect("pull request");
    sql.save_review_draft(
        store::ReviewDraftRecord {
            id: draft_id.clone(),
            pull_request_id,
            local_repository_id: initial.local_repository_id.clone(),
            worktree_id: None,
            base_oid: head_oid.clone(),
            head_oid,
            state: store::ReviewDraftState::Drafting,
            verdict: store::ReviewDraftVerdict::Commented,
            body: "fixture review body".to_owned(),
            updated_at: 1,
        },
        vec![],
    )
    .await
    .expect("review draft");
    let refusal = resolve_review_tab_repository(
        &sql,
        &identity(),
        CONNECTION_ID,
        REMOTE_ID,
        Some(&selected.path),
    )
    .await
    .expect_err("selected repository must not take an unadmitted provider link");
    assert_eq!(refusal.class(), ErrorClass::Refused);
    let current = sql
        .find_repository_provider_link_by_provider_repository(registered.repository.id)
        .await
        .expect("current link query")
        .expect("current link");
    assert_eq!(current, initial);
    let draft = sql.find_review_draft(draft_id).await.expect("draft query").expect("draft");
    assert_eq!(draft.local_repository_id, initial.local_repository_id);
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

#[tokio::test]
async fn review_tab_selected_repository_excludes_other_matching_gui_grants() {
    let selected = common::repository();
    let gui_granted = common::repository();
    selected.repo.remote("origin", REMOTE_URL).expect("selected remote");
    gui_granted.repo.remote("origin", REMOTE_URL).expect("GUI granted remote");
    let sql = Arc::new(
        store::open_app_sql_store(&selected.temp.path().join("app-data")).expect("SQL store"),
    );
    cache_provider_repository(&sql).await;
    let gui_path = gui_granted.path.to_str().expect("GUI repository path");
    let gui_identity =
        repository_identity_from_directory(&gui_granted.path).expect("GUI repository identity");
    store::record_authorized_repository(
        &sql,
        store::DurableGrantee::Gui,
        gui_identity.as_str(),
        gui_path,
    )
    .expect("GUI repository grant");
    let resolved = resolve_review_tab_repository(
        &sql,
        &identity(),
        CONNECTION_ID,
        REMOTE_ID,
        Some(&selected.path),
    )
    .await
    .expect("CLI selected repository resolves without GUI grant");
    let reply = serde_json::to_value(Reply::from_output(&resolved)).expect("resolution reply");
    assert_eq!(reply["result"]["repoPath"], selected.path.to_str().expect("selected path"));
    assert_eq!(reply["result"]["grantRecoveryCount"], 0);
}

#[tokio::test]
async fn review_tab_unrelated_stale_grant_warns_without_blocking_valid_target() {
    let target = common::repository();
    let stale = common::repository();
    let replacement = common::repository();
    target.repo.remote("origin", REMOTE_URL).expect("target remote");
    let sql = Arc::new(
        store::open_app_sql_store(&target.temp.path().join("app-data")).expect("SQL store"),
    );
    cache_provider_repository(&sql).await;
    let local = gitvane_cli::target::Local::open(
        target.path.clone(),
        target.path.clone(),
        target.path.clone(),
        false,
        false,
        None,
    )
    .expect("target local repository");
    bind_review_tab_repository(&sql, &local, &identity(), CONNECTION_ID, REMOTE_ID, None)
        .await
        .expect("target link");
    let target_identity =
        repository_identity_from_directory(&target.path).expect("target identity");
    let stale_identity =
        repository_identity_from_directory(&replacement.path).expect("replacement identity");
    let target_path = target.path.to_str().expect("target path");
    let stale_path = stale.path.to_str().expect("stale path");
    store::record_authorized_repository(
        &sql,
        store::DurableGrantee::Gui,
        target_identity.as_str(),
        target_path,
    )
    .expect("target grant");
    store::record_authorized_repository(
        &sql,
        store::DurableGrantee::Gui,
        stale_identity.as_str(),
        stale_path,
    )
    .expect("stale grant");

    let resolved = resolve_review_tab_repository(&sql, &identity(), CONNECTION_ID, REMOTE_ID, None)
        .await
        .expect("target resolution");
    let reply = serde_json::to_value(Reply::from_output(&resolved)).expect("resolution reply");
    assert_eq!(reply["result"]["repoPath"], target_path);
    assert!(resolved.warning().expect("stale grant warning").contains(stale_path));
    assert!(reply["warning"].as_str().expect("warning field").contains("gv repo grant regrant"));
}

#[tokio::test]
async fn review_tab_requested_stale_grant_fails_with_typed_regrant_cause() {
    let target = common::repository();
    let replacement = common::repository();
    target.repo.remote("origin", REMOTE_URL).expect("target remote");
    let sql = Arc::new(
        store::open_app_sql_store(&target.temp.path().join("app-data")).expect("SQL store"),
    );
    cache_provider_repository(&sql).await;
    let local = gitvane_cli::target::Local::open(
        target.path.clone(),
        target.path.clone(),
        target.path.clone(),
        false,
        false,
        None,
    )
    .expect("target local repository");
    bind_review_tab_repository(&sql, &local, &identity(), CONNECTION_ID, REMOTE_ID, None)
        .await
        .expect("target link");
    let stale_identity =
        repository_identity_from_directory(&replacement.path).expect("replacement identity");
    let target_path = target.path.to_str().expect("target path");
    store::record_authorized_repository(
        &sql,
        store::DurableGrantee::Gui,
        stale_identity.as_str(),
        target_path,
    )
    .expect("stale target grant");

    let refusal = resolve_review_tab_repository(&sql, &identity(), CONNECTION_ID, REMOTE_ID, None)
        .await
        .expect_err("target grant mismatch");
    assert_eq!(refusal.code(), "repository_identity_changed");
    assert!(refusal.message().contains(target_path));
    assert!(refusal.warning().expect("regrant warning").contains("gv repo grant regrant"));
    let grants = store::load_authorized_repositories(&sql, store::DurableGrantee::Gui)
        .expect("unchanged grants");
    assert_eq!(grants.grants.len(), 1);
    assert_eq!(grants.grants[0].identity, stale_identity.as_str());
}

#[test]
fn review_tab_command_reports_an_unconnected_provider_in_json() {
    let fixture = common::repository();
    let data_dir = fixture.temp.path().join("app-data");
    let sql = store::open_app_sql_store(&data_dir).expect("SQL store");
    tokio::runtime::Runtime::new().expect("runtime").block_on(close_gui_owner(&sql, &data_dir));
    drop(sql);
    let output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["--json", "pr", "link", "review-tab", CONNECTION_ID, REMOTE_ID])
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, data_dir)
        .output()
        .expect("gv output");
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).expect("JSON reply");
    assert!(!output.status.success());
    assert_eq!(reply["status"], "failure");
    assert_eq!(reply["code"], "validation");
}
