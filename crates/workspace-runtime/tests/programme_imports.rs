use shared_types::programme::{ProgrammePrSource, ProgrammeQuestionState};
use store::{
    CommitOid, LocalDirectoryPath, RecordId, RepositoryRecord, StackEdgeRecord, StackNodeRecord,
    StackProvenanceRecord, StackRecord,
};
use workspace_runtime::programme_actions::{create, list};
use workspace_runtime::programme_imports::{create_from_stack, nearby};

#[tokio::test]
async fn missing_stack_path_does_not_create_a_programme() {
    let directory = tempfile::tempdir().expect("directory");
    let store = store::open_app_sql_store(directory.path()).expect("store");
    create(&store, "Existing".to_owned(), 1).expect("existing");
    assert!(
        create_from_stack(
            &store,
            "Missing".to_owned(),
            directory.path().join("missing").to_str().expect("path"),
            "stack",
            2
        )
        .await
        .is_err()
    );
    assert_eq!(list(&store, None).await.expect("list").len(), 1);
}

#[tokio::test]
async fn empty_programme_nearby_uses_cache_without_repository_discovery() {
    let directory = tempfile::tempdir().expect("directory");
    let store = store::open_app_sql_store(directory.path()).expect("store");
    let created = create(&store, "Existing".to_owned(), 1).expect("existing");
    assert_eq!(list(&store, None).await.expect("list").len(), 1);
    assert!(nearby(&store, &created.snapshot.programme.id).await.expect("nearby").is_empty());
}

async fn stack_fixture() -> (tempfile::TempDir, store::SqlStore, String, StackRecord) {
    let directory = tempfile::tempdir().expect("directory");
    let store = store::open_app_sql_store(directory.path()).expect("store");
    let path = directory.path().join("fixture.git");
    std::fs::create_dir(&path).expect("git dir");
    std::fs::create_dir(path.join("refs")).expect("refs");
    std::fs::create_dir(path.join("objects")).expect("objects");
    std::fs::write(path.join("HEAD"), "ref: refs/heads/main\n").expect("head");
    std::fs::write(path.join("config"), "[core]\n\tbare = true\n").expect("config");
    let path = std::fs::canonicalize(path).expect("canonical");
    let path = path.to_str().expect("path");
    store
        .upsert_repository(RepositoryRecord {
            id: RecordId::generate().expect("id"),
            canonical_git_dir: LocalDirectoryPath::parse(path).expect("directory path"),
            display_name: "Repository".to_owned(),
            last_opened_at: 1,
            pinned_rank: None,
        })
        .await
        .expect("repository");
    let oid = CommitOid::parse(&"a".repeat(40)).expect("oid");
    let stack = StackRecord {
        id: "stack".to_owned(),
        repository_identity: path.to_owned(),
        trunk_branch: "main".to_owned(),
        display_name: None,
        schema_version: 2,
        provenance: StackProvenanceRecord::Native,
        nodes: vec![
            StackNodeRecord {
                branch_name: "child".to_owned(),
                tip_oid: oid.clone(),
                provider_binding: None,
            },
            StackNodeRecord {
                branch_name: "parent".to_owned(),
                tip_oid: oid.clone(),
                provider_binding: None,
            },
        ],
        edges: vec![
            StackEdgeRecord {
                child_branch: "child".to_owned(),
                parent_branch: "parent".to_owned(),
                fork_oid: oid.clone(),
                primary: true,
            },
            StackEdgeRecord {
                child_branch: "parent".to_owned(),
                parent_branch: "main".to_owned(),
                fork_oid: oid,
                primary: true,
            },
        ],
        native_chain_overrides: Vec::new(),
        frozen_branches: Vec::new(),
        created_at_unix_ms: 1,
        updated_at_unix_ms: 1,
    };
    (directory, store, path.to_owned(), stack)
}

#[tokio::test]
async fn stack_import_orders_dependencies_and_attaches_required_scope_questions() {
    let (_directory, store, path, stack) = stack_fixture().await;
    assert!(store.create_stack(stack, None).await.expect("stack"));
    let imported =
        create_from_stack(&store, "Release".to_owned(), &path, "stack", 2).await.expect("import");
    assert_eq!(imported.snapshot.prs.len(), 2);
    assert_eq!(imported.snapshot.questions.len(), imported.snapshot.prs.len());
    assert!(
        imported
            .snapshot
            .questions
            .iter()
            .all(|question| question.required && question.state == ProgrammeQuestionState::Open)
    );
    assert!(
        imported.snapshot.prs.iter().all(|pr| matches!(pr.source, ProgrammePrSource::Local { .. }))
    );
    assert_eq!(imported.graph.blocking_edges.len(), 1);
    assert!(imported.graph.blocking_cycle.is_none());
    let parent = imported.snapshot.prs.iter().find(|pr| pr.key == "parent").expect("parent");
    let child = imported.snapshot.prs.iter().find(|pr| pr.key == "child").expect("child");
    assert!(parent.stack_position < child.stack_position);
}

async fn bind_parent(
    store: &store::SqlStore,
    stack: &mut StackRecord,
    state: store::PullRequestState,
    ci_status: Option<&str>,
) -> store::PullRequestRecord {
    let registered = store
        .register_pull_request_cache(store::PullRequestCacheRegistration {
            provider_kind: store::StoredProviderKind::GitHub,
            deployment: store::StoredDeployment::Cloud,
            host: store::ProviderHost::parse("github.com").expect("host"),
            origin: "https://github.com:443".to_owned(),
            remote_account_id: "account".to_owned(),
            credential_reference: store::CredentialReference::parse(
                "keychain:github.com/programme-test",
            )
            .expect("credential"),
            login: Some("reviewer".to_owned()),
            remote_repository_id: "remote-repository".to_owned(),
            display_name: "owner/repository".to_owned(),
            full_path: "owner/repository".to_owned(),
        })
        .await
        .expect("register provider");
    let parent = stack.nodes.iter_mut().find(|node| node.branch_name == "parent").expect("parent");
    let cached = store::PullRequestRecord {
        id: RecordId::generate().expect("PR id"),
        provider_repository_id: registered.repository.id,
        remote_pull_request_id: "remote-parent".to_owned(),
        number: 1,
        title: "Parent".to_owned(),
        state,
        head_oid: parent.tip_oid.clone(),
        fetched_at: 1,
        base_oid: None,
        author: None,
        labels: None,
        review_decision: None,
        provider_updated_at: None,
        facts: store::PullRequestFacts {
            ci_status: ci_status.map(str::to_owned),
            ..store::PullRequestFacts::default()
        },
        display: shared_types::PullRequestDisplay::default(),
    };
    store.upsert_pull_request(cached.clone()).await.expect("cached parent");
    parent.provider_binding = Some(store::StackProviderBindingDetails {
        provider: store::StoredProviderKind::GitHub,
        account_id: registered.account.id.as_str().to_owned(),
        remote_repository_id: registered.repository.remote_repository_id,
        source_repository_id: None,
        change_request_number: 1,
        last_seen_head_oid: parent.tip_oid.clone(),
        target_branch: "main".to_owned(),
        state: store::StoredProviderRequestState::Open,
    });
    cached
}

#[tokio::test]
async fn merged_cached_parent_remains_anchor_and_does_not_block_answered_child() {
    use shared_types::programme::{ProgrammeAnswerRequest, ProgrammeBucket, ProgrammePrStatus};
    let (_directory, store, path, mut stack) = stack_fixture().await;
    bind_parent(&store, &mut stack, store::PullRequestState::Merged, None).await;
    assert!(store.create_stack(stack, None).await.expect("stack"));
    let imported =
        create_from_stack(&store, "Release".to_owned(), &path, "stack", 2).await.expect("import");
    assert_eq!(imported.snapshot.prs.len(), 2);
    let parent = imported.snapshot.prs.iter().find(|pr| pr.key == "parent").expect("parent");
    let child = imported.snapshot.prs.iter().find(|pr| pr.key == "child").expect("child");
    assert_eq!(parent.status, ProgrammePrStatus::Merged);
    assert_eq!(child.status, ProgrammePrStatus::WaitsYou);
    assert_eq!(imported.graph.nodes.len(), 2);
    assert_eq!(imported.graph.blocking_edges.len(), 1);
    assert_eq!(imported.board.iter().map(|group| group.pr_ids.len()).sum::<usize>(), 1);
    assert!(imported.board.iter().all(|group| !group.pr_ids.contains(&parent.id)));
    assert_eq!(imported.snapshot.questions.len(), 1);
    let question = &imported.snapshot.questions[0];
    assert_eq!(question.pr_id.as_deref(), Some(child.id.as_str()));
    workspace_runtime::programme_questions::answer_question(
        &store,
        ProgrammeAnswerRequest {
            programme_id: imported.snapshot.programme.id.clone(),
            pr_id: Some(child.id.clone()),
            question_id: question.id.clone(),
            option_id: question.options[0].id.clone(),
            note: None,
            expected_revision: imported.snapshot.programme.revision,
            expected_question_hash: question.content_hash.clone(),
        },
        "reviewer",
        3,
    )
    .expect("answer child");
    let analysed = workspace_runtime::programme::load_and_analyse_programme(
        &store,
        &imported.snapshot.programme.id,
        None,
    )
    .expect("analyse");
    assert_eq!(analysed.next.len(), 1);
    assert_eq!(analysed.next[0].pr_id, child.id);
    assert_eq!(analysed.next[0].bucket, ProgrammeBucket::NeedsApproval);
}

#[tokio::test]
async fn closed_and_locked_provider_stack_nodes_refuse_without_creating_programmes() {
    let mut refused = 0;
    for state in [store::PullRequestState::Closed, store::PullRequestState::Locked] {
        let (_directory, store, path, mut stack) = stack_fixture().await;
        bind_parent(&store, &mut stack, state, None).await;
        assert!(store.create_stack(stack, None).await.expect("stack"));
        create(&store, "Existing".to_owned(), 1).expect("existing");
        assert!(matches!(
            create_from_stack(&store, "Release".to_owned(), &path, "stack", 2).await,
            Err(shared_errors::Error::Programme {
                reason: shared_errors::ProgrammeRejection::InvalidState
            })
        ));
        assert_eq!(list(&store, None).await.expect("list").len(), 1);
        refused += 1;
    }
    assert_eq!(refused, 2);
}

#[tokio::test]
async fn failed_provider_ci_survives_stack_import_and_blocks_approval_after_answer() {
    use shared_types::programme::ProgrammeCiStatus;
    let (_directory, store, path, mut stack) = stack_fixture().await;
    bind_parent(&store, &mut stack, store::PullRequestState::Open, Some("failure")).await;
    assert!(store.create_stack(stack, None).await.expect("stack"));
    let imported =
        create_from_stack(&store, "Release".to_owned(), &path, "stack", 2).await.expect("import");
    assert_eq!(imported.snapshot.prs.len(), 2);
    let parent = imported.snapshot.prs.iter().find(|pr| pr.key == "parent").expect("parent");
    assert_eq!(parent.ci, ProgrammeCiStatus::Red);
    assert_failed_ci_blocks_approval(&store, &imported, &parent.id).await;
}

async fn assert_failed_ci_blocks_approval(
    store: &store::SqlStore,
    imported: &shared_types::programme::ProgrammeAnalysis,
    pr_id: &str,
) {
    use shared_types::programme::{ProgrammeAnswerRequest, ProgrammeBucket};
    let question = imported
        .snapshot
        .questions
        .iter()
        .find(|question| question.pr_id.as_deref() == Some(pr_id))
        .expect("parent scope question");
    let answered = workspace_runtime::programme_questions::answer_question(
        store,
        ProgrammeAnswerRequest {
            programme_id: imported.snapshot.programme.id.clone(),
            pr_id: Some(pr_id.to_owned()),
            question_id: question.id.clone(),
            option_id: question.options[0].id.clone(),
            note: None,
            expected_revision: imported.snapshot.programme.revision,
            expected_question_hash: question.content_hash.clone(),
        },
        "reviewer",
        3,
    )
    .expect("answer parent");
    let analysed = workspace_runtime::programme_imports::current_analysis(
        store,
        &imported.snapshot.programme.id,
        None,
    )
    .await
    .expect("analyse");
    assert!(!analysed.next.is_empty());
    let ranked = analysed.next.iter().find(|ranked| ranked.pr_id == pr_id).expect("ranked parent");
    assert_eq!(ranked.bucket, ProgrammeBucket::Waiting);
    assert!(matches!(
        workspace_runtime::programme_actions::approve(
            store,
            &imported.snapshot.programme.id,
            pr_id,
            answered.revision,
            answered.pr_content_hash.as_deref().expect("parent hash"),
            4,
        )
        .await,
        Err(shared_errors::Error::Programme {
            reason: shared_errors::ProgrammeRejection::InvalidState
        })
    ));
    let saved = store::load_programme(store, &imported.snapshot.programme.id)
        .expect("load")
        .expect("programme");
    assert_eq!(saved.programme.revision, answered.revision);
    assert!(saved.approvals.is_empty());
}

#[tokio::test]
async fn provider_ci_turning_red_after_import_refuses_approval() {
    use shared_types::programme::ProgrammeCiStatus;
    let (_directory, store, path, mut stack) = stack_fixture().await;
    let cached =
        bind_parent(&store, &mut stack, store::PullRequestState::Open, Some("success")).await;
    assert!(store.create_stack(stack, None).await.expect("stack"));
    let imported =
        create_from_stack(&store, "Release".to_owned(), &path, "stack", 2).await.expect("import");
    assert_eq!(imported.snapshot.prs.len(), 2);
    let parent = imported.snapshot.prs.iter().find(|pr| pr.key == "parent").expect("parent");
    assert_eq!(parent.ci, ProgrammeCiStatus::Green);
    store
        .upsert_pull_request(store::PullRequestRecord {
            fetched_at: cached.fetched_at + 1,
            facts: store::PullRequestFacts {
                ci_status: Some("failure".to_owned()),
                ..store::PullRequestFacts::default()
            },
            ..cached
        })
        .await
        .expect("red parent");
    assert_failed_ci_blocks_approval(&store, &imported, &parent.id).await;
}

#[tokio::test]
async fn prerequisite_merged_after_import_no_longer_blocks_answered_child() {
    use shared_types::programme::{ProgrammeAnswerRequest, ProgrammeBucket, ProgrammePrStatus};
    let (_directory, store, path, mut stack) = stack_fixture().await;
    let cached =
        bind_parent(&store, &mut stack, store::PullRequestState::Open, Some("success")).await;
    assert!(store.create_stack(stack, None).await.expect("stack"));
    let imported =
        create_from_stack(&store, "Release".to_owned(), &path, "stack", 2).await.expect("import");
    assert_eq!(imported.snapshot.prs.len(), 2);
    let parent = imported.snapshot.prs.iter().find(|pr| pr.key == "parent").expect("parent");
    let child = imported.snapshot.prs.iter().find(|pr| pr.key == "child").expect("child");
    assert_ne!(parent.status, ProgrammePrStatus::Merged);
    let question = imported
        .snapshot
        .questions
        .iter()
        .find(|question| question.pr_id.as_deref() == Some(child.id.as_str()))
        .expect("child scope question");
    let answered = workspace_runtime::programme_questions::answer_question(
        &store,
        ProgrammeAnswerRequest {
            programme_id: imported.snapshot.programme.id.clone(),
            pr_id: Some(child.id.clone()),
            question_id: question.id.clone(),
            option_id: question.options[0].id.clone(),
            note: None,
            expected_revision: imported.snapshot.programme.revision,
            expected_question_hash: question.content_hash.clone(),
        },
        "reviewer",
        3,
    )
    .expect("answer child");
    let child_hash = answered.pr_content_hash.as_deref().expect("child hash");
    let blocked = workspace_runtime::programme_imports::current_analysis(
        &store,
        &imported.snapshot.programme.id,
        None,
    )
    .await
    .expect("blocked analysis");
    assert!(!blocked.next.is_empty());
    let ranked = blocked.next.iter().find(|ranked| ranked.pr_id == child.id).expect("child");
    assert_eq!(ranked.bucket, ProgrammeBucket::Waiting);
    store
        .upsert_pull_request(store::PullRequestRecord {
            fetched_at: cached.fetched_at + 1,
            state: store::PullRequestState::Merged,
            ..cached
        })
        .await
        .expect("merged parent");
    let unblocked = workspace_runtime::programme_imports::current_analysis(
        &store,
        &imported.snapshot.programme.id,
        None,
    )
    .await
    .expect("unblocked analysis");
    assert!(!unblocked.next.is_empty());
    let ranked = unblocked.next.iter().find(|ranked| ranked.pr_id == child.id).expect("child");
    assert_eq!(ranked.bucket, ProgrammeBucket::NeedsApproval);
    let approved = workspace_runtime::programme_actions::approve(
        &store,
        &imported.snapshot.programme.id,
        &child.id,
        answered.revision,
        child_hash,
        4,
    )
    .await
    .expect("approve child");
    assert_eq!(approved.snapshot.approvals.len(), 1);
    let saved = store::load_programme(&store, &imported.snapshot.programme.id)
        .expect("load")
        .expect("programme");
    let saved_parent = saved.prs.iter().find(|pr| pr.id == parent.id).expect("saved parent");
    assert_eq!(saved_parent.status, ProgrammePrStatus::Merged);
}

async fn link_repository(
    store: &store::SqlStore,
    repository: RepositoryRecord,
    provider_repository: store::ProviderRepositoryRecord,
) {
    store.persist_repository_provider_link(repository, provider_repository, 1).await.expect("link");
}

async fn cached_provider_fixture(
    ci_status: Option<&str>,
    linked: bool,
) -> (tempfile::TempDir, store::SqlStore, RepositoryRecord, store::ProviderRepositoryRecord) {
    let (_directory, store, path, mut stack) = stack_fixture().await;
    bind_parent(&store, &mut stack, store::PullRequestState::Open, ci_status).await;
    let binding = stack
        .nodes
        .iter()
        .find_map(|node| node.provider_binding.as_ref())
        .expect("provider binding");
    let provider_repository = store
        .find_provider_repository_by_remote_id(
            RecordId::parse(&binding.account_id).expect("account"),
            binding.remote_repository_id.clone(),
        )
        .await
        .expect("provider repository lookup")
        .expect("provider repository");
    let repository = store
        .find_repository_by_canonical_git_dir(LocalDirectoryPath::parse(&path).expect("path"))
        .await
        .expect("repository lookup")
        .expect("repository");
    if linked {
        link_repository(&store, repository.clone(), provider_repository.clone()).await;
    }
    let cached = store
        .find_pull_request_by_provider_repository_and_number(provider_repository.id.clone(), 1)
        .await
        .expect("cached PR lookup")
        .expect("cached PR");
    let scope = store::PullRequestSyncScope {
        provider_account_id: provider_repository.provider_account_id.clone(),
        provider_repository_id: provider_repository.id.clone(),
    };
    let sync = store.begin_pull_request_refresh(scope.clone(), 1).await.expect("refresh");
    store
        .ingest_pull_request_page(store::PullRequestPage {
            scope,
            generation: sync.generation,
            expected_revision: sync.revision,
            items: vec![store::PullRequestObservation {
                remote_pull_request_id: cached.remote_pull_request_id,
                number: cached.number,
                title: cached.title,
                state: cached.state,
                head_oid: cached.head_oid,
                base_oid: cached.base_oid,
                author: cached.author,
                labels: cached.labels,
                review_decision: cached.review_decision,
                provider_updated_at: cached.provider_updated_at,
                reviewers: None,
                facts: cached.facts,
                display: cached.display,
            }],
            next_cursor: None,
            observed_at: 2,
        })
        .await
        .expect("complete refresh");
    (_directory, store, repository, provider_repository)
}

async fn add_cached_provider(
    store: &store::SqlStore,
) -> shared_types::programme::ProgrammeAnalysis {
    let created = create(store, "Release".to_owned(), 2).expect("programme");
    let candidates = nearby(store, &created.snapshot.programme.id).await.expect("nearby");
    assert_eq!(candidates.len(), 1);
    let ProgrammePrSource::Provider { identity } = &candidates[0].source else {
        panic!("provider candidate");
    };
    let added = workspace_runtime::programme_imports::add_provider(
        store,
        &created.snapshot.programme.id,
        identity.clone(),
        created.snapshot.programme.revision,
        2,
    )
    .await
    .expect("add");
    assert_eq!(added.snapshot.prs.len(), 1);
    added
}

#[tokio::test]
async fn failed_provider_ci_survives_nearby_add_and_blocks_approval_after_answer() {
    use shared_types::programme::ProgrammeCiStatus;
    let (_directory, store, _repository, _provider) =
        cached_provider_fixture(Some("failure"), true).await;
    let added = add_cached_provider(&store).await;
    assert_eq!(added.snapshot.prs[0].ci, ProgrammeCiStatus::Red);
    assert_failed_ci_blocks_approval(&store, &added, &added.snapshot.prs[0].id).await;
}

#[tokio::test]
async fn provider_pr_added_before_repository_link_resolves_once_linked() {
    use shared_types::programme::{
        ProgrammeAnswerRequest, ProgrammeBucket, ProgrammeRepositoryState,
    };
    let (_directory, store, repository, provider_repository) =
        cached_provider_fixture(Some("success"), false).await;
    let added = add_cached_provider(&store).await;
    let programme_id = added.snapshot.programme.id.clone();
    let pr_id = added.snapshot.prs[0].id.clone();
    assert_eq!(added.snapshot.prs[0].repository_id, provider_repository.id.as_str());
    assert!(matches!(
        added.snapshot.prs[0].repository_state,
        ProgrammeRepositoryState::Unavailable { .. }
    ));
    let question = added
        .snapshot
        .questions
        .iter()
        .find(|question| question.pr_id.as_deref() == Some(pr_id.as_str()))
        .expect("scope question");
    let answered = workspace_runtime::programme_questions::answer_question(
        &store,
        ProgrammeAnswerRequest {
            programme_id: programme_id.clone(),
            pr_id: Some(pr_id.clone()),
            question_id: question.id.clone(),
            option_id: question.options[0].id.clone(),
            note: None,
            expected_revision: added.snapshot.programme.revision,
            expected_question_hash: question.content_hash.clone(),
        },
        "reviewer",
        3,
    )
    .expect("answer");
    let unlinked =
        workspace_runtime::programme_imports::current_analysis(&store, &programme_id, None)
            .await
            .expect("unlinked analysis");
    let ranked = unlinked.next.iter().find(|ranked| ranked.pr_id == pr_id).expect("ranked");
    assert_eq!(ranked.bucket, ProgrammeBucket::Waiting);
    assert!(list(&store, Some(repository.id.as_str())).await.expect("unlinked scope").is_empty());
    link_repository(&store, repository.clone(), provider_repository.clone()).await;
    let scoped = list(&store, Some(repository.id.as_str())).await.expect("linked scope");
    assert_eq!(scoped.len(), 1);
    assert_eq!(scoped[0].id, programme_id);
    assert_eq!(scoped[0].repository_ids, vec![repository.id.as_str().to_owned()]);
    let placeholder = list(&store, Some(provider_repository.id.as_str())).await;
    assert!(placeholder.expect("placeholder scope").is_empty());
    let linked =
        workspace_runtime::programme_imports::current_analysis(&store, &programme_id, None)
            .await
            .expect("linked analysis");
    let pr = linked.snapshot.prs.iter().find(|pr| pr.id == pr_id).expect("linked PR");
    assert_eq!(pr.repository_id, repository.id.as_str());
    assert_eq!(pr.repository_state, ProgrammeRepositoryState::Available);
    assert_eq!(linked.snapshot.programme.repository_ids, vec![repository.id.as_str().to_owned()]);
    let ranked = linked.next.iter().find(|ranked| ranked.pr_id == pr_id).expect("ranked");
    assert_eq!(ranked.bucket, ProgrammeBucket::NeedsApproval);
    let approved = workspace_runtime::programme_actions::approve(
        &store,
        &programme_id,
        &pr_id,
        answered.revision,
        &pr.content_hash,
        4,
    )
    .await
    .expect("approve after link");
    assert_eq!(approved.snapshot.approvals.len(), 1);
    let saved = store::load_programme(&store, &programme_id).expect("load").expect("programme");
    assert_eq!(saved.prs.len(), 1);
    assert_eq!(saved.prs[0].repository_id, repository.id.as_str());
    assert_eq!(saved.prs[0].repository_state, ProgrammeRepositoryState::Available);
    assert_eq!(saved.programme.repository_ids, vec![repository.id.as_str().to_owned()]);
}

#[tokio::test]
async fn provider_ci_import_preserves_known_states_and_rejects_unknown_values() {
    use shared_types::programme::ProgrammeCiStatus;
    let mut imported_count = 0;
    for (status, expected) in [
        (Some("success"), ProgrammeCiStatus::Green),
        (Some("pending"), ProgrammeCiStatus::Running),
        (Some("canceled"), ProgrammeCiStatus::Red),
        (Some("skipped"), ProgrammeCiStatus::Unknown),
        (None, ProgrammeCiStatus::Unknown),
    ] {
        let (_directory, store, path, mut stack) = stack_fixture().await;
        bind_parent(&store, &mut stack, store::PullRequestState::Open, status).await;
        assert!(store.create_stack(stack, None).await.expect("stack"));
        let imported = create_from_stack(&store, "Release".to_owned(), &path, "stack", 2)
            .await
            .expect("import");
        assert_eq!(imported.snapshot.prs.len(), 2);
        let parent = imported.snapshot.prs.iter().find(|pr| pr.key == "parent").expect("parent");
        assert_eq!(parent.ci, expected);
        imported_count += 1;
    }
    assert_eq!(imported_count, 5);
    let (_directory, store, path, mut stack) = stack_fixture().await;
    bind_parent(&store, &mut stack, store::PullRequestState::Open, Some("unrecognized")).await;
    assert!(store.create_stack(stack, None).await.expect("stack"));
    create(&store, "Existing".to_owned(), 1).expect("existing");
    assert!(matches!(
        create_from_stack(&store, "Release".to_owned(), &path, "stack", 2).await,
        Err(shared_errors::Error::Programme {
            reason: shared_errors::ProgrammeRejection::InvalidState
        })
    ));
    assert_eq!(list(&store, None).await.expect("list").len(), 1);
}
