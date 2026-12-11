use git_engine::{
    AdvanceLocalPullRequestHeadOutcome, AdvanceLocalPullRequestHeadRequest,
    CreateLocalPullRequestOutcome, CreateLocalPullRequestRequest, GitEnvironmentPolicy,
    LocalPullRequestId, OpenLocalPullRequestOutcome, create_local_pull_request,
    open_local_pull_request,
};
use git2::{Oid, Repository, Signature, Time};
use shared_errors::{AgentRunError, Error, Result};
use shared_types::agent_runtime::{AgentRunId, AgentRunRequest, IsolationClass, RunKind};
use shared_types::local_agent_review::{
    LocalAgentReviewAvailability, LocalAgentReviewListOutcome, LocalAgentReviewOutcome,
    LocalAgentSuggestionOutcome, LocalAgentSuggestionState, SettleLocalAgentSuggestionRequest,
    StartLocalAgentReviewRequest,
};
use shared_types::{
    DiffFile, LocalPullRequestId as SharedLocalPullRequestId, LocalPullRequestRevisionOid,
};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use tempfile::TempDir;
use workspace_runtime::agent_run_launch::RunLaunchConfig;
use workspace_runtime::agent_runs::RunServices;
use workspace_runtime::jobs::{GitOperationKind, GitScheduler, SchedulerLimits};
use workspace_runtime::local_agent_review::{
    LocalReviewer, accept_local_agent_suggestion, admission_unavailability,
    list_admitted_local_agent_reviews, parse_review_output, settle_admitted_local_agent_suggestion,
    settle_serialized_local_agent_suggestion, start_bound_local_agent_review,
    start_local_agent_review,
};
use workspace_runtime::local_review_quality::LocalReviewSnapshotRead;
use workspace_runtime::local_review_threads::ReviewThreads;
use workspace_runtime::reads::{ReadOperation, ReadServices, execute_read};
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};

const FILE: &str = "fixture.txt";
const MODE: i32 = 0o100644;
const ID: &str = "review-1";
const RUN_ID: [u8; 16] = [7; 16];
const RUN_CAPACITY: usize = 1;
const GOOD_OUTPUT: &str = r#"{"dependencyAudit":"Mirror unavailable; dependency status unknown.","apiAudit":"Changed fixture line.","suggestions":[{"filePath":"fixture.txt","side":"new","line":2,"body":"Check this API change.","replacement":"newer"}]}"#;
const TWO_SUGGESTIONS: &str = r#"{"dependencyAudit":"Mirror unavailable.","apiAudit":"Changed fixture line.","suggestions":[{"filePath":"fixture.txt","side":"new","line":2,"body":"Check first change.","replacement":null},{"filePath":"fixture.txt","side":"new","line":2,"body":"Check second change.","replacement":null}]}"#;
const MIXED_ANCHORS: &str = r#"{"dependencyAudit":"Mirror unavailable.","apiAudit":"Changed fixture lines.","suggestions":[{"filePath":"fixture.txt","side":"new","line":2,"body":"Check first change.","replacement":null},{"filePath":"fixture.txt","side":"new","line":3,"body":"Check second change.","replacement":null},{"filePath":"fixture.txt","side":"new","line":2,"body":"Check third change.","replacement":null}]}"#;
const INCOMPLETE_POOL_STATE: &str = r#"{"accounts":[],"leases":{}}"#;

#[test]
fn admission_maps_missing_repository_and_worktree_without_silencing_other_errors() {
    let repository = shared_errors::Error::RepositoryNotFound { path: FILE.into() };
    let worktree = shared_errors::Error::WorktreeNotAWorkingTree { worktree_path: FILE.to_owned() };
    let unrelated = shared_errors::Error::Validation { reason: FILE.to_owned() };
    assert!(matches!(
        admission_unavailability(&repository),
        Some(LocalAgentReviewAvailability::RepositoryUnavailable)
    ));
    assert!(matches!(
        admission_unavailability(&worktree),
        Some(LocalAgentReviewAvailability::WorktreeUnavailable)
    ));
    assert!(admission_unavailability(&unrelated).is_none());
}

struct FakeReviewer {
    requests: Mutex<Vec<AgentRunRequest>>,
    output: String,
}

impl LocalReviewer for FakeReviewer {
    fn review<'a>(
        &'a self,
        request: AgentRunRequest,
    ) -> Pin<Box<dyn Future<Output = Result<Option<String>>> + Send + 'a>> {
        Box::pin(async move {
            self.requests.lock().expect("requests").push(request);
            Ok(Some(self.output.clone()))
        })
    }
}

fn commit(repository: &Repository, parent: Option<Oid>, content: &str) -> Oid {
    let blob = repository.blob(content.as_bytes()).expect("blob");
    let mut builder = repository.treebuilder(None).expect("builder");
    builder.insert(FILE, blob, MODE).expect("entry");
    let tree = repository.find_tree(builder.write().expect("tree id")).expect("tree");
    let parents =
        parent.map(|oid| vec![repository.find_commit(oid).expect("parent")]).unwrap_or_default();
    let references = parents.iter().collect::<Vec<_>>();
    let signature =
        Signature::new("Fixture", "fixture@example.test", &Time::new(1, 0)).expect("signature");
    repository.commit(None, &signature, &signature, "fixture", &tree, &references).expect("commit")
}

fn fixture() -> (TempDir, String, git_engine::LocalPullRequest) {
    let directory = tempfile::tempdir().expect("tempdir");
    let repository = Repository::init(directory.path()).expect("repository");
    let base = commit(&repository, None, "keep\nold\nbase-tail\n");
    let head = commit(&repository, Some(base), "keep\nnew\nhead-tail\n");
    let path = directory.path().to_str().expect("path").to_owned();
    let created = create_local_pull_request(
        &path,
        &CreateLocalPullRequestRequest {
            id: LocalPullRequestId::parse(ID).expect("id"),
            title: "review".to_owned(),
            base: base.to_string(),
            head: head.to_string(),
        },
        GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("create local PR");
    let CreateLocalPullRequestOutcome::Created(record) = created else {
        panic!("local PR refused");
    };
    (directory, path, record)
}

fn settlement(
    revision: &str,
    suggestion_id: &str,
    accept: bool,
) -> SettleLocalAgentSuggestionRequest {
    SettleLocalAgentSuggestionRequest {
        repository_path: String::new(),
        local_pull_request_id: SharedLocalPullRequestId::new(ID),
        expected_revision_oid: LocalPullRequestRevisionOid::new(revision),
        suggestion_id: suggestion_id.to_owned(),
        accept,
    }
}

fn advance_head(path: &str, record: &git_engine::LocalPullRequest) {
    let id = LocalPullRequestId::parse(ID).expect("id");
    let OpenLocalPullRequestOutcome::Found(current) =
        open_local_pull_request(path, &id).expect("PR")
    else {
        panic!("PR missing")
    };
    let repository = Repository::open(path).expect("repository");
    let next_head = commit(
        &repository,
        Some(Oid::from_str(&record.head_oid).expect("head")),
        "keep\nadvanced\n",
    );
    let advanced = git_engine::advance_local_pull_request_head(
        path,
        &AdvanceLocalPullRequestHeadRequest {
            id,
            expected_revision_oid: current.revision_oid,
            head: next_head.to_string(),
        },
        GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("advance");
    assert!(matches!(advanced, AdvanceLocalPullRequestHeadOutcome::Advanced(_)));
}

#[tokio::test]
async fn generated_review_prompt_passes_agent_run_input_validation() {
    let (_directory, path, record) = fixture();
    let data_directory = tempfile::tempdir().expect("data directory");
    let store = store::open_app_sql_store(data_directory.path()).expect("store");
    let fake = FakeReviewer { requests: Mutex::new(Vec::new()), output: GOOD_OUTPUT.to_owned() };
    let outcome = start_local_agent_review(
        &fake,
        &store,
        StartLocalAgentReviewRequest {
            repository_path: path,
            local_pull_request_id: SharedLocalPullRequestId::new(ID),
            expected_revision_oid: LocalPullRequestRevisionOid::new(record.revision_oid),
        },
    )
    .await
    .expect("review input is valid");
    assert!(matches!(outcome, LocalAgentReviewOutcome::Available(_)));
    let requests = fake.requests.lock().expect("requests");
    assert_eq!(requests.len(), 1);
    requests[0].input.validate().expect("review input validation");
    let instructions = requests[0].input.instructions().as_str();
    assert!(instructions.contains("base-tail"));
    assert!(instructions.contains("head-tail"));
    let diff = instructions.lines().last().expect("prompt diff");
    let files: Vec<serde_json::Value> = serde_json::from_str(diff).expect("structured prompt diff");
    assert_eq!(files.len(), 1);
    let lines = files[0]["lines"].as_array().expect("diff lines");
    assert!(!lines.is_empty());
    assert_eq!(
        lines.iter().filter(|line| line["content"].as_str() == Some("base-tail\n")).count(),
        1
    );
}

#[tokio::test]
async fn unavailable_settlement_lock_preserves_pending_suggestion_and_git_thread() {
    let (_directory, path, record) = fixture();
    let data_directory = tempfile::tempdir().expect("data directory");
    let store = store::open_app_sql_store(data_directory.path()).expect("store");
    let fake = FakeReviewer { requests: Mutex::new(Vec::new()), output: GOOD_OUTPUT.to_owned() };
    let outcome = start_local_agent_review(
        &fake,
        &store,
        StartLocalAgentReviewRequest {
            repository_path: path.clone(),
            local_pull_request_id: SharedLocalPullRequestId::new(ID),
            expected_revision_oid: LocalPullRequestRevisionOid::new(record.revision_oid.clone()),
        },
    )
    .await
    .expect("review");
    let LocalAgentReviewOutcome::Available(report) = outcome else { panic!("review unavailable") };
    assert_eq!(report.suggestions.len(), 1);
    let lock_path = data_directory
        .path()
        .join(workspace_runtime::local_agent_review::SUGGESTION_SETTLEMENT_LOCK_FILE);
    std::os::unix::fs::symlink(data_directory.path().join("missing"), lock_path)
        .expect("unavailable lock");
    let request = settlement(&record.revision_oid, &report.suggestions[0].id, true);
    assert!(matches!(
        settle_serialized_local_agent_suggestion(data_directory.path(), &store, &path, &request)
            .await
            .expect("typed unavailable"),
        LocalAgentSuggestionOutcome::Unavailable(LocalAgentReviewAvailability::StorageUnavailable)
    ));
    let saved = store::get_local_agent_suggestion(
        &store,
        path.clone(),
        ID.to_owned(),
        report.suggestions[0].id.clone(),
        i64::MIN,
    )
    .await
    .expect("suggestion read")
    .expect("suggestion exists");
    assert!(matches!(saved.state, LocalAgentSuggestionState::Pending));
    let threads = ReviewThreads::open(&store, &path, &LocalPullRequestId::parse(ID).expect("id"))
        .expect("threads")
        .threads()
        .expect("thread list");
    assert!(threads.is_empty());
}

#[tokio::test]
async fn accepting_one_suggestion_carries_another_to_the_new_revision() {
    let (_directory, path, record) = fixture();
    let data_directory = tempfile::tempdir().expect("data directory");
    let store = store::open_app_sql_store(data_directory.path()).expect("store");
    let fake =
        FakeReviewer { requests: Mutex::new(Vec::new()), output: TWO_SUGGESTIONS.to_owned() };
    let outcome = start_local_agent_review(
        &fake,
        &store,
        StartLocalAgentReviewRequest {
            repository_path: path.clone(),
            local_pull_request_id: SharedLocalPullRequestId::new(ID),
            expected_revision_oid: LocalPullRequestRevisionOid::new(record.revision_oid.clone()),
        },
    )
    .await
    .expect("review");
    let LocalAgentReviewOutcome::Available(report) = outcome else { panic!("review unavailable") };
    assert_eq!(report.suggestions.len(), 2);
    let first = settlement(&record.revision_oid, &report.suggestions[0].id, true);
    assert!(matches!(
        settle_admitted_local_agent_suggestion(&store, &path, &first).await.expect("first"),
        LocalAgentSuggestionOutcome::Accepted
    ));
    let reopened =
        open_local_pull_request(&path, &LocalPullRequestId::parse(ID).expect("id")).expect("PR");
    let OpenLocalPullRequestOutcome::Found(reopened) = reopened else { panic!("PR missing") };
    let listed = list_admitted_local_agent_reviews(&store, &path, ID).await.expect("list");
    let LocalAgentReviewListOutcome::Available { reports } = listed else {
        panic!("reports unavailable")
    };
    assert_eq!(reports.len(), 1);
    assert_eq!(reports[0].source_revision_oid.as_str(), reopened.revision_oid);
    assert_eq!(reports[0].suggestions[1].source_revision_oid.as_str(), reopened.revision_oid);
    assert!(matches!(&reports[0].suggestions[1].state, LocalAgentSuggestionState::Pending));
    assert!(matches!(
        settle_admitted_local_agent_suggestion(&store, &path, &first)
            .await
            .expect("idempotent first"),
        LocalAgentSuggestionOutcome::Accepted
    ));
    let second = settlement(&reopened.revision_oid, &report.suggestions[1].id, true);
    assert!(matches!(
        settle_admitted_local_agent_suggestion(&store, &path, &second).await.expect("second"),
        LocalAgentSuggestionOutcome::Accepted
    ));
}

#[tokio::test]
async fn retry_reconciles_a_thread_created_before_sql_settlement() {
    let (_directory, path, record) = fixture();
    let data_directory = tempfile::tempdir().expect("data directory");
    let store = store::open_app_sql_store(data_directory.path()).expect("store");
    let fake = FakeReviewer { requests: Mutex::new(Vec::new()), output: GOOD_OUTPUT.to_owned() };
    let outcome = start_local_agent_review(
        &fake,
        &store,
        StartLocalAgentReviewRequest {
            repository_path: path.clone(),
            local_pull_request_id: SharedLocalPullRequestId::new(ID),
            expected_revision_oid: LocalPullRequestRevisionOid::new(record.revision_oid.clone()),
        },
    )
    .await
    .expect("review");
    let LocalAgentReviewOutcome::Available(report) = outcome else { panic!("review unavailable") };
    assert!(matches!(
        accept_local_agent_suggestion(
            &store,
            &path,
            ID,
            &record.revision_oid,
            &report.suggestions[0]
        )
        .expect("thread"),
        LocalAgentSuggestionOutcome::Accepted
    ));
    let request = settlement(&record.revision_oid, &report.suggestions[0].id, true);
    assert!(matches!(
        settle_admitted_local_agent_suggestion(&store, &path, &request).await.expect("retry"),
        LocalAgentSuggestionOutcome::Accepted
    ));
    let saved = store::get_local_agent_suggestion(
        &store,
        path,
        ID.to_owned(),
        report.suggestions[0].id.clone(),
        i64::MIN,
    )
    .await
    .expect("saved")
    .expect("suggestion");
    assert!(matches!(saved.state, LocalAgentSuggestionState::Accepted));
}

#[tokio::test]
async fn retry_carries_pending_anchor_when_head_changes_elsewhere() {
    let (_directory, path, record) = fixture();
    let data_directory = tempfile::tempdir().expect("data directory");
    let store = store::open_app_sql_store(data_directory.path()).expect("store");
    let fake =
        FakeReviewer { requests: Mutex::new(Vec::new()), output: TWO_SUGGESTIONS.to_owned() };
    let outcome = start_local_agent_review(
        &fake,
        &store,
        StartLocalAgentReviewRequest {
            repository_path: path.clone(),
            local_pull_request_id: SharedLocalPullRequestId::new(ID),
            expected_revision_oid: LocalPullRequestRevisionOid::new(record.revision_oid.clone()),
        },
    )
    .await
    .expect("review");
    let LocalAgentReviewOutcome::Available(report) = outcome else { panic!("review unavailable") };
    assert!(matches!(
        accept_local_agent_suggestion(
            &store,
            &path,
            ID,
            &record.revision_oid,
            &report.suggestions[0]
        )
        .expect("thread"),
        LocalAgentSuggestionOutcome::Accepted
    ));
    let after_thread =
        open_local_pull_request(&path, &LocalPullRequestId::parse(ID).expect("id")).expect("PR");
    let OpenLocalPullRequestOutcome::Found(after_thread) = after_thread else {
        panic!("PR missing")
    };
    let repository = Repository::open(&path).expect("repository");
    let next_head = commit(
        &repository,
        Some(Oid::from_str(&record.head_oid).expect("head")),
        "keep\nnew\nmore\n",
    );
    let advanced = git_engine::advance_local_pull_request_head(
        &path,
        &AdvanceLocalPullRequestHeadRequest {
            id: LocalPullRequestId::parse(ID).expect("id"),
            expected_revision_oid: after_thread.revision_oid,
            head: next_head.to_string(),
        },
        GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("advance");
    assert!(matches!(advanced, AdvanceLocalPullRequestHeadOutcome::Advanced(_)));
    let request = settlement(&record.revision_oid, &report.suggestions[0].id, true);
    assert!(matches!(
        settle_admitted_local_agent_suggestion(&store, &path, &request).await.expect("retry"),
        LocalAgentSuggestionOutcome::Accepted
    ));
    let current =
        open_local_pull_request(&path, &LocalPullRequestId::parse(ID).expect("id")).expect("PR");
    let OpenLocalPullRequestOutcome::Found(current) = current else { panic!("PR missing") };
    let listed = list_admitted_local_agent_reviews(&store, &path, ID).await.expect("list");
    let LocalAgentReviewListOutcome::Available { reports } = listed else {
        panic!("reports unavailable")
    };
    assert_eq!(reports[0].suggestions[1].source_revision_oid.as_str(), current.revision_oid);
}

#[tokio::test]
async fn retry_marks_only_changed_pending_anchor_stale() {
    let (_directory, path, record) = fixture();
    let data_directory = tempfile::tempdir().expect("data directory");
    let store = store::open_app_sql_store(data_directory.path()).expect("store");
    let fake = FakeReviewer { requests: Mutex::new(Vec::new()), output: MIXED_ANCHORS.to_owned() };
    let outcome = start_local_agent_review(
        &fake,
        &store,
        StartLocalAgentReviewRequest {
            repository_path: path.clone(),
            local_pull_request_id: SharedLocalPullRequestId::new(ID),
            expected_revision_oid: LocalPullRequestRevisionOid::new(record.revision_oid.clone()),
        },
    )
    .await
    .expect("review");
    let LocalAgentReviewOutcome::Available(report) = outcome else { panic!("review unavailable") };
    assert_eq!(report.suggestions.len(), 3);
    assert!(matches!(
        accept_local_agent_suggestion(
            &store,
            &path,
            ID,
            &record.revision_oid,
            &report.suggestions[0]
        )
        .expect("thread"),
        LocalAgentSuggestionOutcome::Accepted
    ));
    let after_thread =
        open_local_pull_request(&path, &LocalPullRequestId::parse(ID).expect("id")).expect("PR");
    let OpenLocalPullRequestOutcome::Found(after_thread) = after_thread else {
        panic!("PR missing")
    };
    let repository = Repository::open(&path).expect("repository");
    let next_head = commit(
        &repository,
        Some(Oid::from_str(&record.head_oid).expect("head")),
        "keep\nnew\nchanged-tail\n",
    );
    let advanced = git_engine::advance_local_pull_request_head(
        &path,
        &AdvanceLocalPullRequestHeadRequest {
            id: LocalPullRequestId::parse(ID).expect("id"),
            expected_revision_oid: after_thread.revision_oid,
            head: next_head.to_string(),
        },
        GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("advance");
    assert!(matches!(advanced, AdvanceLocalPullRequestHeadOutcome::Advanced(_)));
    let request = settlement(&record.revision_oid, &report.suggestions[0].id, true);
    assert!(matches!(
        settle_admitted_local_agent_suggestion(&store, &path, &request).await.expect("retry"),
        LocalAgentSuggestionOutcome::Accepted
    ));
    let listed = list_admitted_local_agent_reviews(&store, &path, ID).await.expect("list");
    let LocalAgentReviewListOutcome::Available { reports } = listed else {
        panic!("reports unavailable")
    };
    assert!(matches!(&reports[0].suggestions[0].state, LocalAgentSuggestionState::Accepted));
    assert!(matches!(&reports[0].suggestions[1].state, LocalAgentSuggestionState::Stale));
    assert!(matches!(&reports[0].suggestions[2].state, LocalAgentSuggestionState::Pending));
    assert_eq!(reports[0].suggestions[2].source_revision_oid, reports[0].source_revision_oid);
}

#[tokio::test]
async fn rejection_requires_the_pinned_pr_to_exist_at_the_expected_revision() {
    let (_directory, path, record) = fixture();
    let data_directory = tempfile::tempdir().expect("data directory");
    let store = store::open_app_sql_store(data_directory.path()).expect("store");
    let fake = FakeReviewer { requests: Mutex::new(Vec::new()), output: GOOD_OUTPUT.to_owned() };
    let outcome = start_local_agent_review(
        &fake,
        &store,
        StartLocalAgentReviewRequest {
            repository_path: path.clone(),
            local_pull_request_id: SharedLocalPullRequestId::new(ID),
            expected_revision_oid: LocalPullRequestRevisionOid::new(record.revision_oid.clone()),
        },
    )
    .await
    .expect("review");
    let LocalAgentReviewOutcome::Available(report) = outcome else { panic!("review unavailable") };
    let request = settlement(&record.revision_oid, &report.suggestions[0].id, false);
    assert!(matches!(
        accept_local_agent_suggestion(
            &store,
            &path,
            ID,
            &record.revision_oid,
            &report.suggestions[0]
        )
        .expect("thread"),
        LocalAgentSuggestionOutcome::Accepted
    ));
    advance_head(&path, &record);
    assert!(matches!(
        settle_admitted_local_agent_suggestion(&store, &path, &request).await.expect("stale"),
        LocalAgentSuggestionOutcome::Unavailable(LocalAgentReviewAvailability::RevisionChanged)
    ));
    let repository = Repository::open(&path).expect("repository");
    repository.find_reference("refs/local-prs/review-1").expect("ref").delete().expect("delete");
    assert!(matches!(
        settle_admitted_local_agent_suggestion(&store, &path, &request).await.expect("deleted"),
        LocalAgentSuggestionOutcome::Unavailable(
            LocalAgentReviewAvailability::PullRequestUnavailable
        )
    ));
}

#[test]
fn reviewer_output_requires_a_line_in_the_pinned_diff() {
    let files: Vec<DiffFile> = serde_json::from_value(serde_json::json!([{
        "context": null, "contextUnavailableReason": null, "oldPath": FILE, "newPath": FILE,
        "status": "modified", "binary": false,
        "hunks": [{ "selection": null, "header": "@@", "oldStart": 2, "oldLines": 1,
            "newStart": 2, "newLines": 1,
            "lines": [{ "origin": "addition", "oldLineno": null, "newLineno": 2,
                "content": "new", "rawContent": [110, 101, 119] }] }]
    }]))
    .expect("diff");
    let run_id = AgentRunId::from_bytes(RUN_ID);
    let revision = LocalPullRequestRevisionOid::new("a".repeat(40));
    let valid = parse_review_output(GOOD_OUTPUT, run_id, revision.clone(), &files).expect("valid");
    assert_eq!(valid.suggestions.len(), 1);
    for raw in [
        GOOD_OUTPUT.replace("\"line\":2", "\"line\":3"),
        GOOD_OUTPUT.replace(FILE, "../outside.txt"),
        GOOD_OUTPUT.replace("\"side\":\"new\"", "\"side\":\"old\""),
    ] {
        assert!(matches!(
            parse_review_output(&raw, run_id, revision.clone(), &files),
            Err(LocalAgentReviewAvailability::MalformedOutput)
        ));
    }
}

#[tokio::test]
async fn fake_reviewer_pins_revision_and_accepts_only_validated_suggestion() {
    let (_directory, path, record) = fixture();
    let data_directory = tempfile::tempdir().expect("data directory");
    let store = store::open_app_sql_store(data_directory.path()).expect("store");
    let fake = FakeReviewer { requests: Mutex::new(Vec::new()), output: GOOD_OUTPUT.to_owned() };
    let request = StartLocalAgentReviewRequest {
        repository_path: path.clone(),
        local_pull_request_id: SharedLocalPullRequestId::new(ID),
        expected_revision_oid: LocalPullRequestRevisionOid::new(record.revision_oid.clone()),
    };
    let outcome = start_local_agent_review(&fake, &store, request.clone()).await.expect("review");
    let LocalAgentReviewOutcome::Available(report) = outcome else { panic!("review unavailable") };
    {
        let requests = fake.requests.lock().expect("requests");
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].kind, RunKind::Reviewer);
        assert_eq!(requests[0].required_isolation, IsolationClass::MicroVm);
        assert!(requests[0].input.instructions().as_str().contains("\"newPath\":\"fixture.txt\""));
    }
    assert_eq!(report.suggestions.len(), 1);
    assert!(matches!(&report.suggestions[0].state, LocalAgentSuggestionState::Pending));
    let saved = list_admitted_local_agent_reviews(&store, &path, ID).await.expect("saved reviews");
    let LocalAgentReviewListOutcome::Available { reports: saved } = saved else {
        panic!("saved review unavailable")
    };
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].suggestions.len(), 1);
    let accepted = accept_local_agent_suggestion(
        &store,
        &path,
        ID,
        &record.revision_oid,
        &report.suggestions[0],
    )
    .expect("accept");
    assert!(matches!(
        accepted,
        shared_types::local_agent_review::LocalAgentSuggestionOutcome::Accepted
    ));
    let threads = ReviewThreads::open(&store, &path, &LocalPullRequestId::parse(ID).expect("id"))
        .expect("accepted threads")
        .threads()
        .expect("thread list");
    assert_eq!(threads.len(), 1);
    assert_eq!(threads[0].anchor.file_path, FILE);
    assert!(matches!(
        &threads[0].comments[0].author,
        shared_types::LocalReviewAuthor::Agent { .. }
    ));
    advance_head(&path, &record);
    let stale = start_local_agent_review(&fake, &store, request).await.expect("stale review");
    assert!(matches!(
        stale,
        LocalAgentReviewOutcome::Unavailable(LocalAgentReviewAvailability::RevisionChanged)
    ));
    assert_eq!(fake.requests.lock().expect("requests").len(), 1);
}

#[tokio::test]
async fn missing_local_pull_request_returns_typed_unavailable_review_list() {
    let (_directory, path, _) = fixture();
    let data_directory = tempfile::tempdir().expect("data directory");
    let store = store::open_app_sql_store(data_directory.path()).expect("store");
    let outcome = list_admitted_local_agent_reviews(&store, &path, "missing-review")
        .await
        .expect("review list");
    assert!(matches!(
        outcome,
        LocalAgentReviewListOutcome::Unavailable(
            LocalAgentReviewAvailability::PullRequestUnavailable
        )
    ));
}

#[tokio::test]
async fn missing_repository_returns_typed_unavailable_without_running_reviewer() {
    let data_directory = tempfile::tempdir().expect("data directory");
    let store = store::open_app_sql_store(data_directory.path()).expect("store");
    let fake = FakeReviewer { requests: Mutex::new(Vec::new()), output: GOOD_OUTPUT.to_owned() };
    let outcome = start_local_agent_review(
        &fake,
        &store,
        StartLocalAgentReviewRequest {
            repository_path: data_directory
                .path()
                .join("missing")
                .to_str()
                .expect("path")
                .to_owned(),
            local_pull_request_id: SharedLocalPullRequestId::new(ID),
            expected_revision_oid: LocalPullRequestRevisionOid::new("a".repeat(40)),
        },
    )
    .await
    .expect("unavailable");
    assert!(matches!(
        outcome,
        LocalAgentReviewOutcome::Unavailable(LocalAgentReviewAvailability::RepositoryUnavailable)
    ));
    assert!(fake.requests.lock().expect("requests").is_empty());
}

#[test]
fn reviewer_capability_propagates_durable_pool_failure() {
    let directory = tempfile::tempdir().expect("data directory");
    let store = Arc::new(store::open_app_sql_store(directory.path()).expect("store"));
    let leases = Arc::new(
        agents::LeaseService::new(RUN_CAPACITY, Arc::new(agents::SystemLeaseClock))
            .expect("leases"),
    );
    let services = RunServices::new_isolated_no_accounts(
        Arc::new(RepositoryScope::default()),
        Arc::clone(&store),
        GitScheduler::new(Default::default()).unwrap(),
        leases,
        RUN_CAPACITY,
        RunLaunchConfig::default(),
    )
    .expect("services")
    .with_no_accounts();
    assert!(!services.local_reviewer_available().expect("capability"));
    assert!(
        store
            .compare_model_account_pool_state(None, INCOMPLETE_POOL_STATE.to_owned())
            .expect("incomplete pool state")
    );
    assert!(matches!(
        services.local_reviewer_available(),
        Err(Error::AgentRun { reason: AgentRunError::Persistence })
    ));
}

#[tokio::test]
async fn completing_review_preserves_unconfirmed_cancellation_error_and_run_id() {
    let (_directory, path, record) = fixture();
    let data_directory = tempfile::tempdir().expect("data directory");
    let store = store::open_app_sql_store(data_directory.path()).expect("store");
    let prepared = workspace_runtime::local_agent_review::prepare_local_agent_review(
        StartLocalAgentReviewRequest {
            repository_path: path,
            local_pull_request_id: SharedLocalPullRequestId::new(ID),
            expected_revision_oid: LocalPullRequestRevisionOid::new(record.revision_oid),
        },
    )
    .expect("prepare review")
    .expect("review available");
    let submitted = prepared.run_request().run_id;
    let error = workspace_runtime::local_agent_review::complete_local_agent_review(
        &store,
        prepared,
        Err(Error::AgentRun {
            reason: AgentRunError::StopUnconfirmed { run_id: submitted.to_hex() },
        }),
    )
    .await
    .expect_err("unconfirmed stop must not be hidden as unavailable");
    assert!(matches!(
        error,
        Error::AgentRun { reason: AgentRunError::StopUnconfirmed { run_id } }
            if run_id == submitted.to_hex()
    ));
}

struct CancelledDuringCompletionReviewer;

impl LocalReviewer for CancelledDuringCompletionReviewer {
    fn review<'a>(
        &'a self,
        _request: AgentRunRequest,
    ) -> Pin<Box<dyn Future<Output = Result<Option<String>>> + Send + 'a>> {
        Box::pin(async move { Ok(Some(GOOD_OUTPUT.to_owned())) })
    }

    fn cancel_requested(&self) -> bool {
        true
    }
}

#[tokio::test]
async fn cancel_requested_during_completion_resolves_to_cancelled() {
    let (directory, _path, record) = fixture();
    let canonical = directory.path().canonicalize().expect("canonical repository");
    let scope = Arc::new(RepositoryScope::default());
    let identity = repository_identity_from_directory(&canonical).expect("identity");
    scope.grant_repository_identity(identity, &canonical, GrantSource::UserDialog).expect("grant");
    let data_directory = tempfile::tempdir().expect("data directory");
    let store = Arc::new(store::open_app_sql_store(data_directory.path()).expect("store"));
    let error = start_bound_local_agent_review(
        scope,
        &canonical,
        &CancelledDuringCompletionReviewer,
        store,
        StartLocalAgentReviewRequest {
            repository_path: String::new(),
            local_pull_request_id: SharedLocalPullRequestId::new(ID),
            expected_revision_oid: LocalPullRequestRevisionOid::new(record.revision_oid),
        },
    )
    .await
    .expect_err("cancel during completion must not finish");
    assert!(matches!(
        error,
        Error::JobCancelled { cause: shared_errors::JobCancellationCause::RequestedByUser, .. }
    ));
}

const HELD_ADMISSION_CAPACITY: usize = 2;
const HELD_RECORD_CAPACITY: usize = 4;
const HELD_RESULT_BYTES: usize = 32 * 1024 * 1024;
const HELD_DEADLINE: std::time::Duration = std::time::Duration::from_secs(10);
const UNKNOWN_ID: &str = "review-missing";

#[tokio::test]
async fn local_review_reads_complete_while_a_mutation_holds_the_repository() {
    let (_directory, path, record) = fixture();
    let data_directory = tempfile::tempdir().expect("data directory");
    let review_store = Arc::new(store::open_app_sql_store(data_directory.path()).expect("store"));
    let scope = Arc::new(RepositoryScope::default());
    let identity =
        repository_identity_from_directory(std::path::Path::new(&path)).expect("identity");
    scope
        .grant_repository_identity(identity, std::path::Path::new(&path), GrantSource::UserDialog)
        .expect("grant");
    let common = scope.admit(std::path::Path::new(&path)).expect("admit").common().to_path_buf();
    let scheduler = GitScheduler::new(SchedulerLimits {
        admitted: HELD_ADMISSION_CAPACITY,
        records: HELD_RECORD_CAPACITY,
        result_bytes: HELD_RESULT_BYTES,
    })
    .expect("scheduler");
    let (entered, started) = tokio::sync::oneshot::channel();
    let (release, wait) = std::sync::mpsc::channel::<()>();
    let held_scheduler = scheduler.clone();
    let held = tokio::spawn(async move {
        held_scheduler
            .run(
                GitOperationKind::Mutation,
                Some(common),
                Some(workspace_runtime::jobs::named_job("test-scheduler-job").expect("job")),
                move |_| {
                    entered.send(()).expect("entered");
                    wait.recv_timeout(HELD_DEADLINE * 3).expect("release");
                    Ok(())
                },
            )
            .await
    });
    tokio::time::timeout(HELD_DEADLINE, started).await.expect("held").expect("started");
    let read = |operation: ReadOperation| {
        let scope = Arc::clone(&scope);
        let scheduler = scheduler.clone();
        let path = std::path::PathBuf::from(&path);
        let review_store = Arc::clone(&review_store);
        async move {
            tokio::time::timeout(
                HELD_DEADLINE,
                execute_read(
                    scope,
                    &scheduler,
                    ReadServices {
                        review_store: Some(workspace_runtime::reads::ReviewStoreSource::ready(
                            review_store,
                        )),
                        ..ReadServices::default()
                    },
                    path,
                    operation,
                    None,
                    GitEnvironmentPolicy::ScrubInherited,
                ),
            )
            .await
            .expect("read completes while the mutation is held")
        }
    };
    let snapshot =
        read(ReadOperation::LocalReviewSnapshot { id: SharedLocalPullRequestId::new(ID) })
            .await
            .expect("snapshot")
            .into_local_review_snapshot()
            .expect("snapshot result");
    let LocalReviewSnapshotRead::Found { record: found, .. } = snapshot else {
        panic!("snapshot not found");
    };
    assert_eq!(found.revision_oid, LocalPullRequestRevisionOid::new(record.revision_oid.clone()));
    let diff = read(ReadOperation::LocalReviewDiff {
        id: SharedLocalPullRequestId::new(ID),
        expected_revision_oid: LocalPullRequestRevisionOid::new(record.revision_oid.clone()),
    })
    .await
    .expect("diff")
    .into_local_review_diff()
    .expect("diff result");
    let shared_types::ReadLocalPullRequestDiffOutcome::Found { diff } = *diff else {
        panic!("diff refused");
    };
    assert!(!diff.files.is_empty());
    let missing =
        read(ReadOperation::LocalReviewSnapshot { id: SharedLocalPullRequestId::new(UNKNOWN_ID) })
            .await
            .expect("missing snapshot");
    assert!(matches!(
        missing.into_local_review_snapshot().expect("missing result"),
        LocalReviewSnapshotRead::Missing
    ));
    release.send(()).expect("release");
    held.await.expect("join").expect("held mutation");
}
