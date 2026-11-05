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
    assert_eq!(list(&store, None).expect("list").len(), 1);
}

#[tokio::test]
async fn empty_programme_nearby_uses_cache_without_repository_discovery() {
    let directory = tempfile::tempdir().expect("directory");
    let store = store::open_app_sql_store(directory.path()).expect("store");
    let created = create(&store, "Existing".to_owned(), 1).expect("existing");
    assert_eq!(list(&store, None).expect("list").len(), 1);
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
) {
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
    store
        .upsert_pull_request(store::PullRequestRecord {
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
            facts: store::PullRequestFacts::default(),
            display: shared_types::PullRequestDisplay::default(),
        })
        .await
        .expect("cached parent");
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
}

#[tokio::test]
async fn merged_cached_parent_remains_anchor_and_does_not_block_answered_child() {
    use shared_types::programme::{ProgrammeAnswerRequest, ProgrammeBucket, ProgrammePrStatus};
    let (_directory, store, path, mut stack) = stack_fixture().await;
    bind_parent(&store, &mut stack, store::PullRequestState::Merged).await;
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
        bind_parent(&store, &mut stack, state).await;
        assert!(store.create_stack(stack, None).await.expect("stack"));
        create(&store, "Existing".to_owned(), 1).expect("existing");
        assert!(matches!(
            create_from_stack(&store, "Release".to_owned(), &path, "stack", 2).await,
            Err(shared_errors::Error::Programme {
                reason: shared_errors::ProgrammeRejection::InvalidState
            })
        ));
        assert_eq!(list(&store, None).expect("list").len(), 1);
        refused += 1;
    }
    assert_eq!(refused, 2);
}
