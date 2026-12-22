use crate::common;

use common::assert_failure;

#[test]
fn pr_list_refuses_an_unlinked_provider_account_with_typed_json() {
    let fixture = common::repository();
    let data_dir = fixture.temp.path().join("app-data");
    let sql = store::open_app_sql_store(&data_dir).unwrap();
    common::close_gui_owner(&sql, &data_dir);
    drop(sql);
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["pr", "list", "--repo"])
        .arg(&fixture.path)
        .arg("--json")
        .env("GITVANE_DATA_DIR", data_dir)
        .output()
        .unwrap();
    assert!(output.stderr.is_empty());
    let exit = output.status.code().unwrap();
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(exit, 3, "{reply}");
    assert_failure(&reply, "record_not_found", "not_found");
    assert!(!reply["message"].as_str().unwrap().contains("provider_account"));
    assert!(reply["message"].as_str().unwrap().contains("no provider account"));
    assert_eq!(reply.as_object().unwrap().len(), 5);
}

#[test]
fn review_draft_refuses_an_unlinked_provider_account_before_writing() {
    let fixture = common::repository();
    let data_dir = fixture.temp.path().join("app-data");
    let sql = store::open_app_sql_store(&data_dir).unwrap();
    common::close_gui_owner(&sql, &data_dir);
    drop(sql);
    let payload = serde_json::json!({
        "id": "draft",
        "pullRequestId": "request",
        "localRepositoryId": "repository",
        "worktreeId": null,
        "baseOid": fixture.head.to_string(),
        "headOid": fixture.head.to_string(),
        "verdict": "commented",
        "body": "draft",
        "updatedAt": 1,
        "comments": []
    })
    .to_string();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["review", "draft", "--payload", &payload, "--repo"])
        .arg(&fixture.path)
        .arg("--json")
        .env("GITVANE_DATA_DIR", data_dir)
        .output()
        .unwrap();
    assert!(output.stderr.is_empty());
    assert_eq!(output.status.code(), Some(3));
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reply["code"], "record_not_found");
    assert_eq!(reply["class"], "not_found");
    assert!(reply.get("result").is_none());
}

#[test]
fn pr_list_uses_existing_link_when_two_cached_remotes_match() {
    use shared_types::provider::{
        ProviderAccount, ProviderDeployment, ProviderKind, ProviderProfile, ProviderTokenKind,
    };

    let fixture = common::repository();
    fixture.repo.remote("origin", "https://github.com/owner/repo.git").unwrap();
    let data_dir = fixture.temp.path().join("app-data");
    let sql = store::open_app_sql_store(&data_dir).unwrap();
    let profile = ProviderProfile {
        account: ProviderAccount {
            connection_id: "github|https://api.github.com:443|1".to_owned(),
            kind: ProviderKind::GitHub,
            deployment: ProviderDeployment::Cloud,
            account_id: "1".to_owned(),
            login: "tester".to_owned(),
            api_origin: "https://api.github.com:443".to_owned(),
            web_origin: "https://github.com:443".to_owned(),
            server_version: None,
        },
        token_kind: ProviderTokenKind::PersonalAccess,
        proxy: None,
        trusted_root_pem: None,
        oauth: None,
    };
    store::put_provider_profile(&sql, &profile).unwrap();
    let scope = gitvane_core::provider_commands::profile_scope(&profile).unwrap();
    let reference = providers::contract::credential_owner::CredentialOwner::for_api(&scope)
        .reference()
        .unwrap();
    let registration = |full_path: &str, remote_id: &str| store::PullRequestCacheRegistration {
        credential_reference: store::CredentialReference::parse(&reference).unwrap(),
        login: Some("tester".to_owned()),
        ..crate::common::github_cache_registration("1", remote_id, full_path)
    };
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let origin = runtime
        .block_on(sql.register_pull_request_cache(registration("owner/repo", "42")))
        .unwrap();
    let origin_scope = store::PullRequestSyncScope {
        provider_account_id: origin.account.id.clone(),
        provider_repository_id: origin.repository.id.clone(),
    };
    let refresh =
        runtime.block_on(sql.begin_pull_request_refresh(origin_scope.clone(), 10)).unwrap();
    runtime
        .block_on(sql.ingest_pull_request_page(store::PullRequestPage {
            scope: origin_scope,
            generation: refresh.generation,
            expected_revision: refresh.revision,
            items: vec![store::PullRequestObservation {
                remote_pull_request_id: "123".to_owned(),
                number: 123,
                title: "Origin pull request".to_owned(),
                state: store::PullRequestState::Open,
                head_oid: store::CommitOid::parse(&"a".repeat(40)).unwrap(),
                base_oid: None,
                author: None,
                labels: None,
                review_decision: None,
                provider_updated_at: None,
                reviewers: None,
                facts: Default::default(),

                display: Default::default(),
            }],
            next_cursor: None,
            observed_at: 11,
        }))
        .unwrap();
    common::close_gui_owner(&sql, &data_dir);
    drop(sql);
    let first = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["pr", "list", "--repo"])
        .arg(&fixture.path)
        .arg("--json")
        .env("GITVANE_DATA_DIR", &data_dir)
        .output()
        .unwrap();
    assert_eq!(first.status.code(), Some(0));
    let sql = store::open_peer_sql_store(&data_dir).unwrap();
    let fork = runtime
        .block_on(sql.register_pull_request_cache(registration("owner/fork", "43")))
        .unwrap();
    assert_ne!(origin.repository.id, fork.repository.id);
    drop(sql);
    drop(runtime);
    fixture.repo.remote("upstream", "https://github.com/owner/fork.git").unwrap();
    let second = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["pr", "list", "--repo"])
        .arg(&fixture.path)
        .arg("--json")
        .env("GITVANE_DATA_DIR", &data_dir)
        .output()
        .unwrap();
    assert!(second.stderr.is_empty());
    assert_eq!(second.status.code(), Some(0));
    let reply: serde_json::Value = serde_json::from_slice(&second.stdout).unwrap();
    assert_eq!(reply["status"], "success");
    assert_eq!(reply["result"]["providerAccountId"], origin.account.id.as_str());
    assert_eq!(reply["result"]["returned"], 1);
    assert_eq!(reply["result"]["items"].as_array().unwrap().len(), 1);
    assert_eq!(reply["result"]["items"][0]["title"], "Origin pull request");
}
