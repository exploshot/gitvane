use crate::common;

use std::sync::Arc;

use clap::Parser;
use gitvane_cli::commands::pr::{bind_review_tab_repository, resolve_review_tab_repository};
use gitvane_cli::{Cli, Reply};
use gitvane_core::review_drafts::ConnectedAccountIdentity;
use providers::transport::origin::InstanceOrigin;
use serde_json::json;
use shared_errors::ErrorClass;
use std::process::Command;

const CONNECTION_ID: &str = "fixture-connection";
const REMOTE_ID: &str = "fixture-remote";
const MISMATCH_REMOTE_ID: &str = "different-remote";
const HOST: &str = "github.com";
const ORIGIN: &str = "https://github.com";
const ACCOUNT_ID: &str = "fixture-account";
const FULL_PATH: &str = "owner/repository";
const REMOTE_URL: &str = "git@github.com:owner/repository.git";

fn identity() -> ConnectedAccountIdentity {
    ConnectedAccountIdentity {
        provider_kind: store::StoredProviderKind::GitHub,
        deployment: store::StoredDeployment::Cloud,
        host: store::ProviderHost::parse(HOST).expect("provider host"),
        origin: InstanceOrigin::parse(ORIGIN).expect("provider origin"),
        remote_account_id: ACCOUNT_ID.to_owned(),
    }
}

#[tokio::test]
async fn review_tab_bind_and_resolve_require_an_admitted_matching_repository() {
    let fixture = common::repository();
    fixture.repo.remote("origin", REMOTE_URL).expect("matching remote");
    let sql = Arc::new(
        store::open_app_sql_store(&fixture.temp.path().join("app-data")).expect("SQL store"),
    );
    let registered = sql
        .register_pull_request_cache(store::PullRequestCacheRegistration {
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
        .expect("cached provider repository");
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
    let wrong_remote =
        bind_review_tab_repository(&sql, &local, &identity, CONNECTION_ID, MISMATCH_REMOTE_ID)
            .await
            .expect_err("nonmatching remote must be refused");
    assert_eq!(wrong_remote.class(), ErrorClass::NotFound);
    assert!(wrong_remote.message().contains("selected local repository does not match"));
    let refused = serde_json::to_value(Reply::failure(&wrong_remote)).expect("failure envelope");
    assert_eq!(refused["class"], "not_found");
    let bound = bind_review_tab_repository(&sql, &local, &identity, CONNECTION_ID, REMOTE_ID)
        .await
        .expect("bound review tab repository");
    assert_eq!(bound.text, "review tab repository linked\n");
    assert_eq!(
        serde_json::to_value(Reply::from_output(&bound)).expect("bind reply"),
        json!({"status": "success", "schemaVersion": 1, "command": "pr.link.bind", "result": true})
    );
    let ungranted = resolve_review_tab_repository(&sql, &identity, CONNECTION_ID, REMOTE_ID)
        .await
        .expect_err("GUI grant required for resolution");
    assert_eq!(ungranted.class(), ErrorClass::Refused);
    let git_dir = git_engine::repository_identity(path).expect("common directory");
    store::record_authorized_repository(
        &sql,
        store::DurableGrantee::Gui,
        git_dir.to_str().expect("UTF-8 common directory"),
        path,
    )
    .expect("GUI repository grant");
    let resolved = resolve_review_tab_repository(&sql, &identity, CONNECTION_ID, REMOTE_ID)
        .await
        .expect("resolved admitted repository");
    assert!(resolved.text.contains(path));
    let reply = serde_json::to_value(Reply::from_output(&resolved)).expect("resolution reply");
    assert_eq!(reply["command"], "pr.link.review-tab");
    assert_eq!(reply["result"]["repoPath"], path);
    assert_eq!(reply["result"]["grantRecoveryCount"], 0);
}

#[test]
fn review_tab_command_reports_an_unconnected_provider_in_json() {
    let fixture = common::repository();
    let data_dir = fixture.temp.path().join("app-data");
    drop(store::open_app_sql_store(&data_dir).expect("SQL store"));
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
