use crate::common;

use std::collections::BTreeSet;

use clap::{CommandFactory, Parser};
use common::{assert_failure, json_in};
use gitvane_cli::{
    Cli,
    commands::{Command, review::ReviewCommand},
};

#[test]
fn pr_show_marks_unknown_cached_reviewer_kind_unavailable() {
    let request = shared_types::NormalizedPullRequest {
        id: "pull-request".to_owned(),
        provider_repository_id: "repository".to_owned(),
        remote_pull_request_id: "remote-request".to_owned(),
        number: 1,
        title: "Review".to_owned(),
        state: shared_types::PrQueryState::Open,
        head_oid: "a".repeat(40),
        fetched_at: 1,
        base_oid: None,
        author: None,
        labels: None,
        review_decision: None,
        provider_updated_at: None,
        display: shared_types::PullRequestDisplay {
            reviewers: Some(vec![shared_types::PullRequestReviewerDisplay {
                kind: None,
                login: "platform".to_owned(),
                avatar_url: None,
                state: None,
            }]),
            ..Default::default()
        },
    };
    let reviewers = request.display.reviewers.as_ref().expect("reviewer display");
    assert!(!reviewers.is_empty());
    let text = gitvane_cli::views::pull_request_show(&request);
    assert!(text.contains("Reviewers: unavailable: platform\n"));
}

#[test]
fn provider_command_tree_parses_all_requested_paths() {
    let examples: &[&[&str]] = &[
        &["gv", "pr", "list"],
        &["gv", "pr", "show"],
        &["gv", "pr", "sync"],
        &["gv", "review", "draft"],
        &["gv", "review", "submit"],
        &["gv", "branch", "hygiene"],
        &["gv", "review", "create"],
        &["gv", "review", "list"],
        &["gv", "review", "show"],
        &["gv", "review", "comment"],
        &["gv", "review", "provider"],
        &["gv", "review", "mark"],
        &["gv", "review", "analysis"],
        &["gv", "pr", "inbox"],
        &["gv", "pr", "view"],
        &["gv", "pr", "link"],
        &["gv", "pr", "start-check"],
        &["gv", "pr", "browse"],
        &["gv", "pr", "start"],
        &["gv", "pr", "merge"],
        &["gv", "pr", "merge-options"],
        &["gv", "pr", "enable-auto-merge"],
        &["gv", "pr", "disable-auto-merge"],
        &["gv", "pr", "enqueue"],
        &["gv", "pr", "dequeue"],
        &["gv", "pr", "close"],
        &["gv", "pr", "reopen"],
        &["gv", "pr", "ready"],
        &["gv", "pr", "draft"],
        &["gv", "pr", "checkout"],
        &["gv", "pr", "rerun-checks"],
        &["gv", "pr", "rerun-job"],
        &["gv", "pr", "request-reviewers"],
        &["gv", "pr", "remove-reviewers"],
        &["gv", "pr", "labels"],
        &["gv", "pr", "create"],
        &["gv", "pr", "issue"],
        &["gv", "pr", "cache"],
        &["gv", "pr", "search"],
        &["gv", "pr", "thread-open"],
        &["gv", "pr", "thread-post-back"],
        &["gv", "pr", "outbox-list"],
        &["gv", "pr", "outbox-flush"],
        &["gv", "pr", "outbox-retry"],
        &["gv", "pr", "outbox-discard"],
        &["gv", "pr", "outbox-resolve"],
        &["gv", "pr", "defer"],
        &["gv", "pr", "deferred"],
        &["gv", "pr", "undefer"],
        &["gv", "review", "local"],
    ];
    let tree = Cli::command();
    let mut requested = BTreeSet::new();
    for group in ["pr", "review"] {
        for leaf in tree.find_subcommand(group).unwrap().get_subcommands() {
            requested.insert((group.to_owned(), leaf.get_name().to_owned()));
        }
    }
    let hygiene = tree.find_subcommand("branch").unwrap().find_subcommand("hygiene").unwrap();
    requested.insert(("branch".to_owned(), hygiene.get_name().to_owned()));
    let exercised: BTreeSet<(String, String)> =
        examples.iter().map(|path| (path[1].to_owned(), path[2].to_owned())).collect();
    assert_eq!(exercised, requested);
    assert_eq!(examples.len(), requested.len());
    assert!(matches!(
        Cli::try_parse_from(examples[0].iter().copied()).unwrap().command,
        Command::Pr { .. }
    ));
    assert!(Cli::try_parse_from(examples[1].iter().copied()).is_err());
    assert!(matches!(
        Cli::try_parse_from(examples[2].iter().copied()).unwrap().command,
        Command::Pr { .. }
    ));
    assert!(Cli::try_parse_from(examples[3].iter().copied()).is_ok());
    assert!(Cli::try_parse_from(examples[4].iter().copied()).is_err());
    assert!(matches!(
        Cli::try_parse_from(examples[5].iter().copied()).unwrap().command,
        Command::Branch { .. }
    ));
    assert!(Cli::try_parse_from(examples[6].iter().copied()).is_err());
    assert!(matches!(
        Cli::try_parse_from(examples[7].iter().copied()).unwrap().command,
        Command::Review { command: ReviewCommand::List }
    ));
    assert!(Cli::try_parse_from(examples[8].iter().copied()).is_err());
    assert!(Cli::try_parse_from(examples[9].iter().copied()).is_err());
    assert!(Cli::try_parse_from(examples[10].iter().copied()).is_err());
    assert!(Cli::try_parse_from(examples[11].iter().copied()).is_err());
    assert!(Cli::try_parse_from(examples[12].iter().copied()).is_err());
    assert!(
        Cli::try_parse_from(examples.last().expect("review local path").iter().copied()).is_err()
    );
    assert!(matches!(
        Cli::try_parse_from([
            "gv", "review", "create", "local-1", "--title", "T", "--base", "main", "--head",
            "topic"
        ])
        .unwrap()
        .command,
        Command::Review { command: ReviewCommand::Create { .. } }
    ));
    assert!(matches!(
        Cli::try_parse_from(["gv", "review", "show", "local-1"]).unwrap().command,
        Command::Review { command: ReviewCommand::Show { .. } }
    ));
    assert!(Cli::try_parse_from(["gv", "pr", "list", "--connection-id", "github"]).is_err());
    assert!(Cli::try_parse_from(["gv", "review", "draft", "--payload", "{}"]).is_ok());
    assert!(
        Cli::try_parse_from([
            "gv",
            "review",
            "submit",
            "--payload",
            "{}",
            "--token-env",
            "GV_TOKEN"
        ])
        .is_ok()
    );
}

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

const REPOSITORY_JSON: &str = r#"{"connectionId":"c","remoteId":"r","fullPath":"o/r","webUrl":"https://example.test/o/r","canWrite":true}"#;

#[test]
fn pr_merge_options_refuses_an_unlinked_provider_account_with_typed_json() {
    let fixture = common::repository();
    let data_dir = fixture.temp.path().join("app-data");
    let sql = store::open_app_sql_store(&data_dir).unwrap();
    common::close_gui_owner(&sql, &data_dir);
    drop(sql);
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["pr", "merge-options", "--repo"])
        .arg(&fixture.path)
        .args(["--repository", REPOSITORY_JSON, "--number", "1", "--expected-head"])
        .arg("0".repeat(40))
        .arg("--json")
        .env("GITVANE_DATA_DIR", data_dir)
        .output()
        .unwrap();
    assert!(output.stderr.is_empty());
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(output.status.code(), Some(3), "{reply}");
    assert_failure(&reply, "record_not_found", "not_found");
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
fn pr_list_and_show_use_existing_link_with_two_cached_remotes() {
    use shared_types::provider::{
        ProviderAccount, ProviderDeployment, ProviderKind, ProviderProfile, ProviderTokenKind,
    };
    use store::{PullRequestObservation, PullRequestPage, PullRequestSyncScope};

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
    let registration = store::PullRequestCacheRegistration {
        provider_kind: store::StoredProviderKind::GitHub,
        deployment: store::StoredDeployment::Cloud,
        host: store::ProviderHost::parse("github.com").unwrap(),
        origin: format!("https://{}:443", "github.com"),
        remote_account_id: "1".to_owned(),
        credential_reference: store::CredentialReference::parse(&reference).unwrap(),
        login: Some("tester".to_owned()),
        remote_repository_id: "42".to_owned(),
        display_name: "owner/repo".to_owned(),
        full_path: "owner/repo".to_owned(),
    };
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let mut second_registration = registration.clone();
    second_registration.remote_repository_id = "43".to_owned();
    second_registration.display_name = "other/repo".to_owned();
    second_registration.full_path = "other/repo".to_owned();
    let registered = runtime.block_on(sql.register_pull_request_cache(registration)).unwrap();
    assert_eq!(registered.repository.provider_account_id, registered.account.id);
    let scope = PullRequestSyncScope {
        provider_account_id: registered.account.id.clone(),
        provider_repository_id: registered.repository.id.clone(),
    };
    let refresh = runtime.block_on(sql.begin_pull_request_refresh(scope.clone(), 10)).unwrap();
    runtime
        .block_on(sql.ingest_pull_request_page(PullRequestPage {
            scope: scope.clone(),
            generation: refresh.generation,
            expected_revision: refresh.revision,
            items: vec![PullRequestObservation {
                remote_pull_request_id: "123".to_owned(),
                number: 123,
                title: "Fix cached output".to_owned(),
                state: store::PullRequestState::Open,
                head_oid: store::CommitOid::parse(&"a".repeat(40)).unwrap(),
                base_oid: Some(store::CommitOid::parse(&"b".repeat(40)).unwrap()),
                author: Some("tester".to_owned()),
                labels: Some(vec!["bug".to_owned()]),
                review_decision: Some(store::PullRequestReviewDecision::Approved),
                provider_updated_at: Some(11),
                reviewers: None,
                facts: Default::default(),

                display: shared_types::PullRequestDisplay {
                    draft: Some(true),
                    head_branch: Some("feature/cache".to_owned()),
                    base_branch: Some("main".to_owned()),
                    ci_rollup: Some("success".to_owned()),
                    ci_success_count: Some(3),
                    ci_failure_count: Some(0),
                    ci_pending_count: Some(1),
                    reviewers: Some(vec![
                        shared_types::PullRequestReviewerDisplay {
                            kind: Some(shared_types::PullRequestReviewerDisplayKind::User),
                            login: "reviewer".to_owned(),
                            avatar_url: Some("https://example.com/reviewer.png".to_owned()),
                            state: None,
                        },
                        shared_types::PullRequestReviewerDisplay {
                            kind: Some(shared_types::PullRequestReviewerDisplayKind::User),
                            login: "platform".to_owned(),
                            avatar_url: None,
                            state: None,
                        },
                        shared_types::PullRequestReviewerDisplay {
                            kind: Some(shared_types::PullRequestReviewerDisplayKind::Team),
                            login: "platform".to_owned(),
                            avatar_url: None,
                            state: None,
                        },
                    ]),
                    assignees: None,
                    comment_count: Some(4),
                    additions: Some(12),
                    deletions: Some(3),
                    changed_file_count: Some(2),
                    labels: Some(vec![shared_types::PullRequestLabelDisplay {
                        name: "ready".to_owned(),
                        color: Some("#abcdef".to_owned()),
                    }]),
                    description: Some("Review this change".to_owned()),
                    stack_position: Some(2),
                    stack_size: Some(3),
                    stack_name: None,
                    created_at: None,
                    closed_at: None,
                    mergeability: None,
                },
            }],
            next_cursor: None,
            observed_at: 11,
        }))
        .unwrap();
    let cached = runtime.block_on(sql.list_pull_requests(scope.provider_repository_id)).unwrap();
    let population = cached.len();
    assert!(population > 0);
    assert_eq!(population, 1);
    let pull_request_id = cached[0].id.as_str().to_owned();
    runtime.block_on(sql.close()).unwrap();
    #[cfg(unix)]
    assert!(common::gui_owner_lock_is_free(&data_dir));
    drop(sql);
    drop(runtime);
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["pr", "list", "--repo"])
        .arg(&fixture.path)
        .env("GITVANE_DATA_DIR", &data_dir)
        .output()
        .unwrap();
    assert!(output.stderr.is_empty());
    assert_eq!(output.status.code(), Some(0));
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.ends_with('\n'));
    assert!(text.contains("NUMBER"));
    assert!(text.contains("123"));
    assert!(text.contains("Fix cached output"));
    assert!(text.contains("open"));
    assert!(text.contains("tester"));
    assert!(text.contains("bug"));
    assert!(text.contains("feature/cache"));
    assert!(text.contains("main"));
    assert!(text.contains("COMMENTS"));
    assert!(text.contains("4"));
    assert!(text.contains("approved"));
    assert!(text.contains("11"));
    assert_eq!(text.matches("Fix cached output").count(), population);

    let output = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["pr", "show", &pull_request_id, "--repo"])
        .arg(&fixture.path)
        .env("GITVANE_DATA_DIR", &data_dir)
        .output()
        .unwrap();
    assert!(output.stderr.is_empty());
    assert_eq!(output.status.code(), Some(0));
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.ends_with('\n'));
    assert!(text.contains("Id: "));
    assert!(text.contains("Repository: "));
    assert!(text.contains("Remote id: 123"));
    assert!(text.contains("Number: 123"));
    assert!(text.contains("Title: Fix cached output"));
    assert!(text.contains("State: open"));
    assert!(text.contains("Author: tester"));
    assert!(text.contains(&format!("Base oid: {}", "b".repeat(40))));
    assert!(text.contains(&format!("Head oid: {}", "a".repeat(40))));
    assert!(text.contains("Review decision: approved"));
    assert!(text.contains("Labels: bug"));
    assert!(text.contains("Fetched at: 11"));
    assert!(text.contains("Updated at: 11"));
    assert!(text.contains("Draft: true"));
    assert!(text.contains("Head branch: feature/cache"));
    assert!(text.contains("Base branch: main"));
    assert!(text.contains("CI rollup: success"));
    assert!(text.contains("CI success: 3"));
    assert!(text.contains("CI failure: 0"));
    assert!(text.contains("CI pending: 1"));
    assert!(text.contains("Reviewers: user: reviewer (https://example.com/reviewer.png), user: platform, team: platform\n"));
    assert!(text.contains("Comments: 4"));
    assert!(text.contains("Additions: 12"));
    assert!(text.contains("Deletions: 3"));
    assert!(text.contains("Changed files: 2"));
    assert!(text.contains("Label colors: ready (#abcdef)"));
    assert!(text.contains("Description: Review this change"));
    assert!(text.contains("Stack: #2"));

    fixture.repo.remote("secondary", "https://github.com/other/repo.git").unwrap();
    let sql = store::open_app_sql_store(&data_dir).unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let second = runtime.block_on(sql.register_pull_request_cache(second_registration)).unwrap();
    assert_ne!(second.repository.id, registered.repository.id);
    runtime.block_on(sql.close()).unwrap();
    #[cfg(unix)]
    assert!(common::gui_owner_lock_is_free(&data_dir));
    drop(sql);
    drop(runtime);

    let output = std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["pr", "list", "--repo"])
        .arg(&fixture.path)
        .arg("--json")
        .env("GITVANE_DATA_DIR", &data_dir)
        .output()
        .unwrap();
    assert!(output.stderr.is_empty());
    assert_eq!(output.status.code(), Some(0));
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reply["status"], "success");
    assert_eq!(reply["schemaVersion"], 1);
    assert_eq!(reply["command"], "pr.list");
    assert_eq!(reply["result"]["providerAccountId"], registered.account.id.as_str());
    assert_eq!(reply["result"]["returned"], population);
    assert_eq!(reply["result"]["items"].as_array().unwrap().len(), population);
    assert_eq!(reply["result"]["items"][0]["title"], "Fix cached output");
}

#[test]
fn branch_hygiene_classifies_a_real_repository_and_shapes_json() {
    let fixture = common::repository();
    let head = fixture.repo.find_commit(fixture.head).unwrap();
    fixture.repo.branch("topic", &head, false).unwrap();
    let base = fixture.repo.head().unwrap().shorthand().unwrap().to_owned();
    let population = fixture.repo.branches(Some(git2::BranchType::Local)).unwrap().count();
    assert!(population > 1);
    let (exit, reply) = json_in(&fixture.path, ["branch", "hygiene", "--base", &base]);
    assert_eq!(exit, 0, "{reply}");
    assert_eq!(reply["status"], "success");
    assert_eq!(reply["command"], "branch.hygiene");
    assert_eq!(reply["schemaVersion"], 1);
    let entries = reply["result"]["entries"].as_array().unwrap();
    assert_eq!(entries.len(), population - 1);
    assert_eq!(entries[0]["branchName"], "topic");
    let health = reply["result"]["health"]["rows"].as_array().unwrap();
    assert_eq!(health.len(), population);
    let topic = health.iter().find(|row| row["branchName"] == "topic").unwrap();
    assert_eq!(topic["ahead"], 0);
    assert_eq!(topic["behind"], 0);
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
        provider_kind: store::StoredProviderKind::GitHub,
        deployment: store::StoredDeployment::Cloud,
        host: store::ProviderHost::parse("github.com").unwrap(),
        origin: format!("https://{}:443", "github.com"),
        remote_account_id: "1".to_owned(),
        credential_reference: store::CredentialReference::parse(&reference).unwrap(),
        login: Some("tester".to_owned()),
        remote_repository_id: remote_id.to_owned(),
        display_name: full_path.to_owned(),
        full_path: full_path.to_owned(),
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
