use git_engine::{
    AdvanceLocalPullRequestHeadOutcome, AdvanceLocalPullRequestHeadRequest,
    CreateLocalPullRequestOutcome, CreateLocalPullRequestRequest, GitEnvironmentPolicy,
    LocalPullRequestId, OpenLocalPullRequestOutcome, create_local_pull_request,
    open_local_pull_request,
};
use git_fixtures::commit_blobs;
use git2::{Oid, Repository};
use shared_errors::Result;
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
use std::sync::Mutex;
use tempfile::TempDir;
use workspace_runtime::local_agent_review::{
    LocalReviewer, accept_local_agent_suggestion, list_admitted_local_agent_reviews,
    parse_review_output, read_review_report, settle_admitted_local_agent_suggestion,
    settle_serialized_local_agent_suggestion,
};
use workspace_runtime::local_review_threads::ReviewThreads;

const FILE: &str = "fixture.txt";
const ID: &str = "review-1";
const RUN_ID: [u8; 16] = [7; 16];
const GOOD_OUTPUT: &str = r#"{"dependencyAudit":"Mirror unavailable; dependency status unknown.","apiAudit":"Changed fixture line.","suggestions":[{"filePath":"fixture.txt","side":"new","line":2,"body":"Check this API change.","replacement":"newer"}]}"#;
const TWO_SUGGESTIONS: &str = r#"{"dependencyAudit":"Mirror unavailable.","apiAudit":"Changed fixture line.","suggestions":[{"filePath":"fixture.txt","side":"new","line":2,"body":"Check first change.","replacement":null},{"filePath":"fixture.txt","side":"new","line":2,"body":"Check second change.","replacement":null}]}"#;
const MIXED_ANCHORS: &str = r#"{"dependencyAudit":"Mirror unavailable.","apiAudit":"Changed fixture lines.","suggestions":[{"filePath":"fixture.txt","side":"new","line":2,"body":"Check first change.","replacement":null},{"filePath":"fixture.txt","side":"new","line":3,"body":"Check second change.","replacement":null},{"filePath":"fixture.txt","side":"new","line":2,"body":"Check third change.","replacement":null}]}"#;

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
    commit_blobs(repository, None, parent, &[(FILE, content)], "fixture")
}

fn fixture() -> (TempDir, String, git_engine::LocalPullRequest) {
    let (directory, repository) = git_fixtures::repository();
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
async fn unavailable_settlement_lock_preserves_pending_suggestion_and_git_thread() {
    let (_directory, path, record) = fixture();
    let data_directory = tempfile::tempdir().expect("data directory");
    let store = store::open_app_sql_store(data_directory.path()).expect("store");
    let fake = FakeReviewer { requests: Mutex::new(Vec::new()), output: GOOD_OUTPUT.to_owned() };
    let outcome = review_fixture(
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
    let outcome = review_fixture(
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
    let outcome = review_fixture(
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
async fn retry_marks_only_changed_pending_anchor_stale() {
    let (_directory, path, record) = fixture();
    let data_directory = tempfile::tempdir().expect("data directory");
    let store = store::open_app_sql_store(data_directory.path()).expect("store");
    let fake = FakeReviewer { requests: Mutex::new(Vec::new()), output: MIXED_ANCHORS.to_owned() };
    let outcome = review_fixture(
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
    let outcome = review_fixture(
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
    let outcome = review_fixture(&fake, &store, request.clone()).await.expect("review");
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
    let stale = review_fixture(&fake, &store, request).await.expect("stale review");
    assert!(matches!(
        stale,
        LocalAgentReviewOutcome::Unavailable(LocalAgentReviewAvailability::RevisionChanged)
    ));
    assert_eq!(fake.requests.lock().expect("requests").len(), 1);
}

async fn review_fixture(
    reviewer: &dyn LocalReviewer,
    store: &store::SqlStore,
    request: shared_types::local_agent_review::StartLocalAgentReviewRequest,
) -> shared_errors::Result<shared_types::local_agent_review::LocalAgentReviewOutcome> {
    let prepared = match workspace_runtime::local_agent_review::prepare_local_agent_review(request)?
    {
        Ok(prepared) => prepared,
        Err(reason) => {
            return Ok(shared_types::local_agent_review::LocalAgentReviewOutcome::Unavailable(
                reason,
            ));
        }
    };
    let reviewed = reviewer.review(prepared.run_request()).await;
    workspace_runtime::local_agent_review::complete_local_agent_review(store, prepared, reviewed)
        .await
}

#[test]
fn review_report_is_read_without_a_diff_within_the_byte_limits() {
    let report = read_review_report(GOOD_OUTPUT).expect("report");
    assert_eq!(report.suggestions.len(), 1);
    assert_eq!(report.suggestions[0].line, 2);
    let oversized = GOOD_OUTPUT.replace("Changed fixture line.", &"a".repeat(4097));
    assert!(matches!(
        read_review_report(&oversized),
        Err(LocalAgentReviewAvailability::MalformedOutput)
    ));
}

#[test]
fn a_reply_inside_one_code_fence_is_read() {
    for reply in [format!("```json\n{GOOD_OUTPUT}\n```"), format!(" ```\n{GOOD_OUTPUT}\n```\n")] {
        read_review_report(&reply).expect("fenced report");
    }
    assert!(read_review_report(&format!("Here it is\n```json\n{GOOD_OUTPUT}\n```")).is_err());
}
