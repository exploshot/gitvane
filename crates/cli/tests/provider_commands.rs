use crate::common;

use common::assert_failure;

#[test]
fn pr_list_refuses_an_unlinked_provider_account_with_typed_json() {
    let fixture = common::repository();
    let data_dir = fixture.temp.path().join("app-data");
    let sql = store::open_app_sql_store(&data_dir).unwrap();
    common::close_gui_owner(&sql, &data_dir);
    drop(sql);
    let (exit, reply) = common::json_data(&data_dir, &fixture.path, &["pr", "list"]);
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
    let (exit, reply) =
        common::json_data(&data_dir, &fixture.path, &["review", "draft", "--payload", &payload]);
    assert_eq!(exit, 3);
    assert_eq!(reply["code"], "record_not_found");
    assert_eq!(reply["class"], "not_found");
    assert!(reply.get("result").is_none());
}

#[test]
fn pr_list_uses_existing_link_when_two_cached_remotes_match() {
    let fixture = common::repository();
    fixture.repo.remote("origin", "https://github.com/owner/repo.git").unwrap();
    let data_dir = fixture.temp.path().join("app-data");
    let sql = store::open_app_sql_store(&data_dir).unwrap();
    let profile =
        crate::common::github_profile("github|https://api.github.com:443|1", "1", "tester");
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
    runtime.block_on(common::ingest_pull_requests(
        &sql,
        &origin,
        vec![store::PullRequestObservation {
            title: "Origin pull request".to_owned(),
            ..common::pull_request_observation(
                123,
                store::PullRequestState::Open,
                'a',
                Default::default(),
            )
        }],
        10,
    ));
    common::close_gui_owner(&sql, &data_dir);
    drop(sql);
    let (first_exit, _) = common::json_data(&data_dir, &fixture.path, &["pr", "list"]);
    assert_eq!(first_exit, 0);
    let sql = store::open_peer_sql_store(&data_dir).unwrap();
    let fork = runtime
        .block_on(sql.register_pull_request_cache(registration("owner/fork", "43")))
        .unwrap();
    assert_ne!(origin.repository.id, fork.repository.id);
    drop(sql);
    drop(runtime);
    fixture.repo.remote("upstream", "https://github.com/owner/fork.git").unwrap();
    let (exit, reply) = common::json_data(&data_dir, &fixture.path, &["pr", "list"]);
    assert_eq!(exit, 0);
    assert_eq!(reply["status"], "success");
    assert_eq!(reply["result"]["providerAccountId"], origin.account.id.as_str());
    assert_eq!(reply["result"]["returned"], 1);
    assert_eq!(reply["result"]["items"].as_array().unwrap().len(), 1);
    assert_eq!(reply["result"]["items"][0]["title"], "Origin pull request");
}
