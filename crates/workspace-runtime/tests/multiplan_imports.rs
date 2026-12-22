use shared_types::multiplan::{MultiplanPrSource, MultiplanQuestionState};
use store::{
    CommitOid, LocalDirectoryPath, RecordId, RepositoryRecord, StackEdgeRecord, StackNodeRecord,
    StackProvenanceRecord, StackRecord,
};
use workspace_runtime::multiplan_actions::{create, list};
use workspace_runtime::multiplan_imports::{create_from_stack, nearby};
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};

#[tokio::test]
async fn missing_stack_path_does_not_create_a_multiplan() {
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
async fn empty_multiplan_nearby_uses_cache_without_repository_discovery() {
    let directory = tempfile::tempdir().expect("directory");
    let store = store::open_app_sql_store(directory.path()).expect("store");
    let created = create(&store, "Existing".to_owned(), 1).expect("existing");
    assert_eq!(list(&store, None).await.expect("list").len(), 1);
    assert!(nearby(&store, &created.snapshot.multiplan.id).await.expect("nearby").is_empty());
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
            .all(|question| question.required && question.state == MultiplanQuestionState::Open)
    );
    assert!(
        imported.snapshot.prs.iter().all(|pr| matches!(pr.source, MultiplanPrSource::Local { .. }))
    );
    let directory_name = |path: &std::path::Path| {
        path.file_name().and_then(|name| name.to_str()).expect("directory name").to_owned()
    };
    let checkout = std::path::Path::new(&path);
    let expected_owner = directory_name(checkout.parent().expect("parent"));
    let expected_name = directory_name(checkout);
    let expected_multiplan_repositories = 2;
    let repositories = imported.snapshot.prs.iter().map(|pr| &pr.repository).collect::<Vec<_>>();
    assert_eq!(repositories.len(), expected_multiplan_repositories);
    assert!(repositories.iter().all(|repository| repository.owner == expected_owner
        && repository.name == expected_name
        && repository.local_path.as_deref() == Some(path.as_str())));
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
                "keychain:github.com/multiplan-test",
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
    use shared_types::multiplan::{MultiplanAnswerRequest, MultiplanBucket, MultiplanPrStatus};
    let (_directory, store, path, mut stack) = stack_fixture().await;
    bind_parent(&store, &mut stack, store::PullRequestState::Merged, None).await;
    assert!(store.create_stack(stack, None).await.expect("stack"));
    let imported =
        create_from_stack(&store, "Release".to_owned(), &path, "stack", 2).await.expect("import");
    assert_eq!(imported.snapshot.prs.len(), 2);
    let parent = imported.snapshot.prs.iter().find(|pr| pr.key == "parent").expect("parent");
    let child = imported.snapshot.prs.iter().find(|pr| pr.key == "child").expect("child");
    assert_eq!(parent.status, MultiplanPrStatus::Merged);
    assert_eq!(child.status, MultiplanPrStatus::WaitsYou);
    assert_eq!(imported.graph.nodes.len(), 2);
    assert_eq!(imported.graph.blocking_edges.len(), 1);
    assert_eq!(imported.board.iter().map(|group| group.pr_ids.len()).sum::<usize>(), 1);
    assert!(imported.board.iter().all(|group| !group.pr_ids.contains(&parent.id)));
    assert_eq!(imported.snapshot.questions.len(), 1);
    let question = &imported.snapshot.questions[0];
    assert_eq!(question.pr_id.as_deref(), Some(child.id.as_str()));
    workspace_runtime::multiplan_questions::answer_question(
        &store,
        MultiplanAnswerRequest {
            multiplan_id: imported.snapshot.multiplan.id.clone(),
            pr_id: Some(child.id.clone()),
            question_id: question.id.clone(),
            option_id: question.options[0].id.clone(),
            note: None,
            expected_revision: imported.snapshot.multiplan.revision,
            expected_question_hash: question.content_hash.clone(),
        },
        "reviewer",
        3,
    )
    .expect("answer child");
    let analysed = workspace_runtime::multiplan::load_and_analyse_multiplan(
        &store,
        &imported.snapshot.multiplan.id,
        None,
    )
    .expect("analyse");
    assert_eq!(analysed.next.len(), 1);
    assert_eq!(analysed.next[0].pr_id, child.id);
    assert_eq!(analysed.next[0].bucket, MultiplanBucket::NeedsApproval);
}

#[tokio::test]
async fn closed_and_locked_provider_stack_nodes_refuse_without_creating_multiplans() {
    let mut refused = 0;
    for state in [store::PullRequestState::Closed, store::PullRequestState::Locked] {
        let (_directory, store, path, mut stack) = stack_fixture().await;
        bind_parent(&store, &mut stack, state, None).await;
        assert!(store.create_stack(stack, None).await.expect("stack"));
        create(&store, "Existing".to_owned(), 1).expect("existing");
        assert!(matches!(
            create_from_stack(&store, "Release".to_owned(), &path, "stack", 2).await,
            Err(shared_errors::Error::Multiplan {
                reason: shared_errors::MultiplanRejection::InvalidState
            })
        ));
        assert_eq!(list(&store, None).await.expect("list").len(), 1);
        refused += 1;
    }
    assert_eq!(refused, 2);
}

#[tokio::test]
async fn failed_provider_ci_survives_stack_import_and_keeps_waiting_after_answer() {
    use shared_types::multiplan::MultiplanCiStatus;
    let (_directory, store, path, mut stack) = stack_fixture().await;
    bind_parent(&store, &mut stack, store::PullRequestState::Open, Some("failure")).await;
    assert!(store.create_stack(stack, None).await.expect("stack"));
    let imported =
        create_from_stack(&store, "Release".to_owned(), &path, "stack", 2).await.expect("import");
    assert_eq!(imported.snapshot.prs.len(), 2);
    let parent = imported.snapshot.prs.iter().find(|pr| pr.key == "parent").expect("parent");
    assert_eq!(parent.ci, MultiplanCiStatus::Red);
    assert_failed_ci_keeps_pr_waiting(&store, &imported, &parent.id).await;
}

async fn assert_failed_ci_keeps_pr_waiting(
    store: &store::SqlStore,
    imported: &shared_types::multiplan::MultiplanAnalysis,
    pr_id: &str,
) {
    use shared_types::multiplan::{MultiplanAnswerRequest, MultiplanBucket};
    let question = imported
        .snapshot
        .questions
        .iter()
        .find(|question| question.pr_id.as_deref() == Some(pr_id))
        .expect("parent scope question");
    let answered = workspace_runtime::multiplan_questions::answer_question(
        store,
        MultiplanAnswerRequest {
            multiplan_id: imported.snapshot.multiplan.id.clone(),
            pr_id: Some(pr_id.to_owned()),
            question_id: question.id.clone(),
            option_id: question.options[0].id.clone(),
            note: None,
            expected_revision: imported.snapshot.multiplan.revision,
            expected_question_hash: question.content_hash.clone(),
        },
        "reviewer",
        3,
    )
    .expect("answer parent");
    let analysed = workspace_runtime::multiplan_imports::current_analysis(
        store,
        &imported.snapshot.multiplan.id,
        None,
    )
    .await
    .expect("analyse");
    assert!(!analysed.next.is_empty());
    let ranked = analysed.next.iter().find(|ranked| ranked.pr_id == pr_id).expect("ranked parent");
    assert_eq!(ranked.bucket, MultiplanBucket::Waiting);
    let saved = store::load_multiplan(store, &imported.snapshot.multiplan.id)
        .expect("load")
        .expect("multiplan");
    assert_eq!(saved.multiplan.revision, answered.revision);
    assert!(saved.approvals.is_empty());
}

#[tokio::test]
async fn provider_ci_turning_red_after_import_keeps_waiting() {
    use shared_types::multiplan::MultiplanCiStatus;
    let (_directory, store, path, mut stack) = stack_fixture().await;
    let cached =
        bind_parent(&store, &mut stack, store::PullRequestState::Open, Some("success")).await;
    assert!(store.create_stack(stack, None).await.expect("stack"));
    let imported =
        create_from_stack(&store, "Release".to_owned(), &path, "stack", 2).await.expect("import");
    assert_eq!(imported.snapshot.prs.len(), 2);
    let parent = imported.snapshot.prs.iter().find(|pr| pr.key == "parent").expect("parent");
    assert_eq!(parent.ci, MultiplanCiStatus::Green);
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
    assert_failed_ci_keeps_pr_waiting(&store, &imported, &parent.id).await;
}

#[tokio::test]
async fn prerequisite_merged_after_import_no_longer_blocks_answered_child() {
    use shared_types::multiplan::{MultiplanAnswerRequest, MultiplanBucket, MultiplanPrStatus};
    let (_directory, store, path, mut stack) = stack_fixture().await;
    let cached =
        bind_parent(&store, &mut stack, store::PullRequestState::Open, Some("success")).await;
    assert!(store.create_stack(stack, None).await.expect("stack"));
    let imported =
        create_from_stack(&store, "Release".to_owned(), &path, "stack", 2).await.expect("import");
    assert_eq!(imported.snapshot.prs.len(), 2);
    let parent = imported.snapshot.prs.iter().find(|pr| pr.key == "parent").expect("parent");
    let child = imported.snapshot.prs.iter().find(|pr| pr.key == "child").expect("child");
    assert_ne!(parent.status, MultiplanPrStatus::Merged);
    let question = imported
        .snapshot
        .questions
        .iter()
        .find(|question| question.pr_id.as_deref() == Some(child.id.as_str()))
        .expect("child scope question");
    workspace_runtime::multiplan_questions::answer_question(
        &store,
        MultiplanAnswerRequest {
            multiplan_id: imported.snapshot.multiplan.id.clone(),
            pr_id: Some(child.id.clone()),
            question_id: question.id.clone(),
            option_id: question.options[0].id.clone(),
            note: None,
            expected_revision: imported.snapshot.multiplan.revision,
            expected_question_hash: question.content_hash.clone(),
        },
        "reviewer",
        3,
    )
    .expect("answer child");
    let blocked = workspace_runtime::multiplan_imports::current_analysis(
        &store,
        &imported.snapshot.multiplan.id,
        None,
    )
    .await
    .expect("blocked analysis");
    assert!(!blocked.next.is_empty());
    let ranked = blocked.next.iter().find(|ranked| ranked.pr_id == child.id).expect("child");
    assert_eq!(ranked.bucket, MultiplanBucket::Waiting);
    store
        .upsert_pull_request(store::PullRequestRecord {
            fetched_at: cached.fetched_at + 1,
            state: store::PullRequestState::Merged,
            ..cached
        })
        .await
        .expect("merged parent");
    let unblocked = workspace_runtime::multiplan_imports::current_analysis(
        &store,
        &imported.snapshot.multiplan.id,
        None,
    )
    .await
    .expect("unblocked analysis");
    assert!(!unblocked.next.is_empty());
    let ranked = unblocked.next.iter().find(|ranked| ranked.pr_id == child.id).expect("child");
    assert_eq!(ranked.bucket, MultiplanBucket::NeedsApproval);
    let refreshed_parent =
        unblocked.snapshot.prs.iter().find(|pr| pr.id == parent.id).expect("refreshed parent");
    assert_eq!(refreshed_parent.status, MultiplanPrStatus::Merged);
}

async fn link_repository(
    store: &store::SqlStore,
    repository: RepositoryRecord,
    provider_repository: store::ProviderRepositoryRecord,
) {
    store.persist_repository_provider_link(repository, provider_repository, 1).await.expect("link");
}

pub(crate) async fn cached_provider_fixture(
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
) -> shared_types::multiplan::MultiplanAnalysis {
    let created = create(store, "Release".to_owned(), 2).expect("multiplan");
    let candidates = nearby(store, &created.snapshot.multiplan.id).await.expect("nearby");
    assert_eq!(candidates.len(), 1);
    let MultiplanPrSource::Provider { identity } = &candidates[0].source else {
        panic!("provider candidate");
    };
    let added = workspace_runtime::multiplan_imports::add_providers(
        store,
        &created.snapshot.multiplan.id,
        vec![identity.clone()],
        created.snapshot.multiplan.revision,
        2,
    )
    .await
    .expect("add");
    assert_eq!(added.snapshot.prs.len(), 1);
    added
}

#[tokio::test]
async fn failed_provider_ci_survives_nearby_add_and_keeps_waiting_after_answer() {
    use shared_types::multiplan::MultiplanCiStatus;
    let (_directory, store, _repository, _provider) =
        cached_provider_fixture(Some("failure"), true).await;
    let added = add_cached_provider(&store).await;
    assert_eq!(added.snapshot.prs[0].ci, MultiplanCiStatus::Red);
    assert_failed_ci_keeps_pr_waiting(&store, &added, &added.snapshot.prs[0].id).await;
}

#[tokio::test]
async fn provider_pr_added_before_repository_link_resolves_once_linked() {
    use shared_types::multiplan::{
        MultiplanAnswerRequest, MultiplanBucket, MultiplanRepositoryState,
    };
    let (_directory, store, repository, provider_repository) =
        cached_provider_fixture(Some("success"), false).await;
    let added = add_cached_provider(&store).await;
    let multiplan_id = added.snapshot.multiplan.id.clone();
    let pr_id = added.snapshot.prs[0].id.clone();
    assert_eq!(added.snapshot.prs[0].repository_id, provider_repository.id.as_str());
    assert_eq!(added.snapshot.prs[0].repository_state, MultiplanRepositoryState::NotOpenedLocally);
    let (expected_owner, expected_name) =
        provider_repository.full_path.rsplit_once('/').expect("owner and name");
    assert_eq!(added.snapshot.prs[0].repository.owner, expected_owner);
    assert_eq!(added.snapshot.prs[0].repository.name, expected_name);
    assert_eq!(added.snapshot.prs[0].repository.local_path, None);
    let question = added
        .snapshot
        .questions
        .iter()
        .find(|question| question.pr_id.as_deref() == Some(pr_id.as_str()))
        .expect("scope question");
    workspace_runtime::multiplan_questions::answer_question(
        &store,
        MultiplanAnswerRequest {
            multiplan_id: multiplan_id.clone(),
            pr_id: Some(pr_id.clone()),
            question_id: question.id.clone(),
            option_id: question.options[0].id.clone(),
            note: None,
            expected_revision: added.snapshot.multiplan.revision,
            expected_question_hash: question.content_hash.clone(),
        },
        "reviewer",
        3,
    )
    .expect("answer");
    let unlinked =
        workspace_runtime::multiplan_imports::current_analysis(&store, &multiplan_id, None)
            .await
            .expect("unlinked analysis");
    let ranked = unlinked.next.iter().find(|ranked| ranked.pr_id == pr_id).expect("ranked");
    assert_eq!(ranked.bucket, MultiplanBucket::Waiting);
    assert!(list(&store, Some(repository.id.as_str())).await.expect("unlinked scope").is_empty());
    link_repository(&store, repository.clone(), provider_repository.clone()).await;
    let scoped = list(&store, Some(repository.id.as_str())).await.expect("linked scope");
    assert_eq!(scoped.len(), 1);
    assert_eq!(scoped[0].id, multiplan_id);
    assert_eq!(scoped[0].repository_ids, vec![repository.id.as_str().to_owned()]);
    let placeholder = list(&store, Some(provider_repository.id.as_str())).await;
    assert!(placeholder.expect("placeholder scope").is_empty());
    let linked =
        workspace_runtime::multiplan_imports::current_analysis(&store, &multiplan_id, None)
            .await
            .expect("linked analysis");
    let pr = linked.snapshot.prs.iter().find(|pr| pr.id == pr_id).expect("linked PR");
    assert_eq!(pr.repository_id, repository.id.as_str());
    assert_eq!(pr.repository_state, MultiplanRepositoryState::Available);
    assert_eq!(pr.repository.owner, expected_owner);
    assert_eq!(pr.repository.name, expected_name);
    assert_eq!(pr.repository.local_path.as_deref(), Some(repository.canonical_git_dir.as_str()));
    assert_eq!(linked.snapshot.multiplan.repository_ids, vec![repository.id.as_str().to_owned()]);
    let ranked = linked.next.iter().find(|ranked| ranked.pr_id == pr_id).expect("ranked");
    assert_eq!(ranked.bucket, MultiplanBucket::NeedsApproval);
}

#[tokio::test]
async fn provider_ci_import_preserves_known_states_and_rejects_unknown_values() {
    use shared_types::multiplan::MultiplanCiStatus;
    let mut imported_count = 0;
    for (status, expected) in [
        (Some("success"), MultiplanCiStatus::Green),
        (Some("pending"), MultiplanCiStatus::Running),
        (Some("canceled"), MultiplanCiStatus::Red),
        (Some("skipped"), MultiplanCiStatus::Unknown),
        (None, MultiplanCiStatus::Unknown),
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
        Err(shared_errors::Error::Multiplan {
            reason: shared_errors::MultiplanRejection::InvalidState
        })
    ));
    assert_eq!(list(&store, None).await.expect("list").len(), 1);
}

#[tokio::test]
async fn new_provider_head_invalidates_ci_and_approval_recorded_for_the_old_head() {
    use shared_types::multiplan::{MultiplanApproval, MultiplanCiStatus};
    let (_directory, store, path, mut stack) = stack_fixture().await;
    let cached =
        bind_parent(&store, &mut stack, store::PullRequestState::Open, Some("success")).await;
    assert!(store.create_stack(stack, None).await.expect("stack"));
    let imported =
        create_from_stack(&store, "Release".to_owned(), &path, "stack", 2).await.expect("import");
    let multiplan_id = imported.snapshot.multiplan.id.clone();
    let parent_id =
        imported.snapshot.prs.iter().find(|pr| pr.key == "parent").expect("parent").id.clone();
    let bound = workspace_runtime::multiplan_selectors::refresh(&store, &multiplan_id, 3)
        .await
        .expect("bind head");
    let mut snapshot = bound.snapshot;
    let parent = snapshot.prs.iter().find(|pr| pr.id == parent_id).expect("parent");
    assert_eq!(parent.ci, MultiplanCiStatus::Green);
    snapshot.approvals.push(MultiplanApproval {
        pr_id: parent_id.clone(),
        approved_content_hash: parent.content_hash.clone(),
        approved_by: "reviewer".to_owned(),
        approved_at_ms: 4,
        decisions: Vec::new(),
    });
    let revision = snapshot.multiplan.revision;
    snapshot.multiplan.revision = revision + 1;
    store::save_multiplan_at_revision(&store, snapshot, revision).expect("save approval");
    store
        .upsert_pull_request(store::PullRequestRecord {
            fetched_at: cached.fetched_at + 1,
            head_oid: CommitOid::parse(&"b".repeat(40)).expect("new head"),
            ..cached
        })
        .await
        .expect("new head");
    let refreshed = workspace_runtime::multiplan_selectors::refresh(&store, &multiplan_id, 5)
        .await
        .expect("refresh new head");
    let parent = refreshed.snapshot.prs.iter().find(|pr| pr.id == parent_id).expect("parent");
    assert_eq!(parent.ci, MultiplanCiStatus::Unknown);
    let approval = refreshed
        .snapshot
        .approvals
        .iter()
        .find(|approval| approval.pr_id == parent_id)
        .expect("approval kept");
    assert!(approval.approved_content_hash.starts_with(store::INVALIDATED_APPROVAL_PREFIX));
    assert_eq!(
        workspace_runtime::multiplan::approval_state(&refreshed.snapshot, &parent_id)
            .expect("state"),
        shared_types::multiplan::MultiplanApprovalState::Changed
    );
}

#[tokio::test]
async fn current_analysis_invalidates_on_head_change_and_restores_ci_on_next_read() {
    use shared_types::multiplan::MultiplanCiStatus;
    let (_directory, store, path, mut stack) = stack_fixture().await;
    let cached =
        bind_parent(&store, &mut stack, store::PullRequestState::Open, Some("success")).await;
    assert!(store.create_stack(stack, None).await.expect("stack"));
    let imported =
        create_from_stack(&store, "Release".to_owned(), &path, "stack", 2).await.expect("import");
    let multiplan_id = imported.snapshot.multiplan.id.clone();
    let parent_id =
        imported.snapshot.prs.iter().find(|pr| pr.key == "parent").expect("parent").id.clone();
    workspace_runtime::multiplan_selectors::refresh(&store, &multiplan_id, 3)
        .await
        .expect("bind head");
    store
        .upsert_pull_request(store::PullRequestRecord {
            fetched_at: cached.fetched_at + 1,
            head_oid: CommitOid::parse(&"b".repeat(40)).expect("new head"),
            ..cached
        })
        .await
        .expect("new head");
    let ci_of = |analysis: &shared_types::multiplan::MultiplanAnalysis| {
        analysis.snapshot.prs.iter().find(|pr| pr.id == parent_id).expect("parent").ci
    };
    let first = workspace_runtime::multiplan_imports::current_analysis(&store, &multiplan_id, None)
        .await
        .expect("first read");
    assert_eq!(ci_of(&first), MultiplanCiStatus::Unknown);
    assert_eq!(
        store::load_multiplan_pr_heads(&store, &multiplan_id).expect("heads").get(&parent_id),
        Some(&"b".repeat(40))
    );
    let second =
        workspace_runtime::multiplan_imports::current_analysis(&store, &multiplan_id, None)
            .await
            .expect("second read");
    assert_eq!(ci_of(&second), MultiplanCiStatus::Green);
}

#[tokio::test]
async fn provider_pr_starts_only_on_the_derived_target_branch() {
    use shared_errors::{Error, MultiplanRejection};
    use shared_types::multiplan::MultiplanAnswerRequest;
    use workspace_runtime::multiplan::{
        approve, build_target_branch, rejected, start_approved_build,
    };
    let (_directory, store, repository, provider_repository) =
        cached_provider_fixture(Some("success"), true).await;
    let path = repository.canonical_git_dir.as_str().to_owned();
    let git = git2::Repository::open(&path).expect("open");
    let tree = git.treebuilder(None).expect("builder").write().expect("tree");
    let tree = git.find_tree(tree).expect("find tree");
    let author = git2::Signature::now("Author", "author@example.com").expect("signature");
    let head = git
        .commit(Some("refs/heads/parent"), &author, &author, "parent", &tree, &[])
        .expect("commit");
    let cached = store
        .find_pull_request_by_provider_repository_and_number(provider_repository.id, 1)
        .await
        .expect("cached PR lookup")
        .expect("cached PR");
    store
        .upsert_pull_request(store::PullRequestRecord {
            fetched_at: cached.fetched_at + 10,
            head_oid: CommitOid::parse(&head.to_string()).expect("oid"),
            facts: store::PullRequestFacts {
                head_ref_name: Some("parent".to_owned()),
                ..cached.facts.clone()
            },
            ..cached
        })
        .await
        .expect("head branch");
    store
        .upsert_worktree(store::WorktreeRecord {
            id: RecordId::generate().expect("worktree id"),
            repository_id: repository.id.clone(),
            last_known_path: LocalDirectoryPath::parse(&path).expect("worktree path"),
            last_seen_at: 1,
            presence: store::WorktreePresence::Present,
        })
        .await
        .expect("worktree");
    let added = add_cached_provider(&store).await;
    let multiplan_id = added.snapshot.multiplan.id.clone();
    let pr_id = added.snapshot.prs[0].id.clone();
    let question = added
        .snapshot
        .questions
        .iter()
        .find(|question| question.pr_id.as_deref() == Some(pr_id.as_str()))
        .expect("scope question");
    workspace_runtime::multiplan_questions::answer_question(
        &store,
        MultiplanAnswerRequest {
            multiplan_id: multiplan_id.clone(),
            pr_id: Some(pr_id.clone()),
            question_id: question.id.clone(),
            option_id: question.options[0].id.clone(),
            note: None,
            expected_revision: added.snapshot.multiplan.revision,
            expected_question_hash: question.content_hash.clone(),
        },
        "reviewer",
        3,
    )
    .expect("answer");
    let current =
        workspace_runtime::multiplan_imports::current_analysis(&store, &multiplan_id, None)
            .await
            .expect("analysis");
    let pr = current.snapshot.prs.iter().find(|entry| entry.id == pr_id).expect("provider PR");
    approve(&store, &multiplan_id, &pr.key, current.snapshot.multiplan.revision, &pr.content_hash)
        .expect("approve");
    let target = build_target_branch(&store, &multiplan_id, &pr.key).await.expect("derived target");
    assert_eq!(target, "refs/heads/parent");
    let scope = RepositoryScope::default();
    let directory = std::path::Path::new(&path);
    scope
        .grant_repository_identity(
            repository_identity_from_directory(directory).expect("identity"),
            directory,
            GrantSource::HostConfiguration,
        )
        .expect("grant");
    let store = std::sync::Arc::new(store);
    for (expected, rejection) in [
        ("refs/heads/main", MultiplanRejection::ApprovalRequired),
        (target.as_str(), MultiplanRejection::BuildBlocked),
    ] {
        let outcome = start_approved_build(
            std::sync::Arc::clone(&store),
            &scope,
            |_| Err(rejected(MultiplanRejection::BuildBlocked)),
            &multiplan_id,
            &pr.key,
            &pr.repository_id,
            Some(expected),
        )
        .await;
        assert!(
            matches!(outcome, Err(Error::Multiplan { reason }) if reason == rejection),
            "{expected}"
        );
    }
}
