use git_engine::{
    CreateLocalPullRequestOutcome, CreateLocalPullRequestRequest, GitEnvironmentPolicy,
    ListLocalReviewThreadsOutcome, LocalPullRequestId, LocalReviewAuthor,
    OpenLocalPullRequestOutcome, create_local_pull_request, list_local_review_threads,
    open_local_pull_request,
};
use git2::{Oid, Repository, Signature, Time};
use shared_errors::Result;
use shared_types::agent_runtime::{AgentRunId, AgentRunRequest, IsolationClass, RunKind};
use shared_types::local_agent_review::{
    LocalAgentReviewAvailability, LocalAgentReviewListOutcome, LocalAgentReviewOutcome,
    LocalAgentSuggestionState, StartLocalAgentReviewRequest,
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
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::local_agent_review::{
    LocalReviewer, accept_local_agent_suggestion, list_local_agent_reviews, parse_review_output,
    start_local_agent_review,
};
use workspace_runtime::repository_scope::RepositoryScope;

const FILE: &str = "fixture.txt";
const MODE: i32 = 0o100644;
const ID: &str = "review-1";
const RUN_ID: [u8; 16] = [7; 16];
const RUN_CAPACITY: usize = 1;
const GOOD_OUTPUT: &str = r#"{"dependencyAudit":"Mirror unavailable; dependency status unknown.","apiAudit":"Changed fixture line.","suggestions":[{"filePath":"fixture.txt","side":"new","line":2,"body":"Check this API change.","replacement":"newer"}]}"#;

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
    let base = commit(&repository, None, "keep\nold\n");
    let head = commit(&repository, Some(base), "keep\nnew\n");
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
    let requests = fake.requests.lock().expect("requests");
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].kind, RunKind::Reviewer);
    assert_eq!(requests[0].required_isolation, IsolationClass::MicroVm);
    assert!(requests[0].input.instructions().as_str().contains("\"newPath\":\"fixture.txt\""));
    drop(requests);
    assert_eq!(report.suggestions.len(), 1);
    assert!(matches!(&report.suggestions[0].state, LocalAgentSuggestionState::Pending));
    let saved = list_local_agent_reviews(&store, &path, ID).await.expect("saved reviews");
    let LocalAgentReviewListOutcome::Available { reports: saved } = saved else {
        panic!("saved review unavailable")
    };
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].suggestions.len(), 1);
    let accepted =
        accept_local_agent_suggestion(&path, ID, &record.revision_oid, &report.suggestions[0])
            .expect("accept");
    assert!(matches!(
        accepted,
        shared_types::local_agent_review::LocalAgentSuggestionOutcome::Accepted
    ));
    let threads = list_local_review_threads(
        &path,
        &LocalPullRequestId::parse(ID).expect("id"),
        &record.revision_oid,
    )
    .expect("threads");
    assert!(matches!(threads, ListLocalReviewThreadsOutcome::Refused(_)));
    let reopened = open_local_pull_request(&path, &LocalPullRequestId::parse(ID).expect("id"))
        .expect("reopen local PR");
    let OpenLocalPullRequestOutcome::Found(reopened) = reopened else {
        panic!("local PR missing after acceptance")
    };
    let threads = list_local_review_threads(
        &path,
        &LocalPullRequestId::parse(ID).expect("id"),
        &reopened.revision_oid,
    )
    .expect("accepted threads");
    let ListLocalReviewThreadsOutcome::Listed { threads, .. } = threads else {
        panic!("accepted thread missing")
    };
    assert_eq!(threads.len(), 1);
    assert_eq!(threads[0].anchor.file_path, FILE);
    assert!(matches!(&threads[0].comments[0].author, LocalReviewAuthor::Agent { .. }));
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
    let outcome =
        list_local_agent_reviews(&store, &path, "missing-review").await.expect("review list");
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
fn reviewer_capability_is_false_without_microvm_or_mcp() {
    let directory = tempfile::tempdir().expect("data directory");
    let store = Arc::new(store::open_app_sql_store(directory.path()).expect("store"));
    let leases = Arc::new(
        agents::LeaseService::new(RUN_CAPACITY, Arc::new(agents::SystemLeaseClock::default()))
            .expect("leases"),
    );
    let services = RunServices::new_isolated_no_accounts(
        Arc::new(RepositoryScope::default()),
        store,
        GitScheduler::default(),
        leases,
        RUN_CAPACITY,
        RunLaunchConfig::default(),
    )
    .expect("services");
    assert!(!services.local_reviewer_available());
}
