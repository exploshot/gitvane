use git2::{Oid, Repository, Signature, Time};
use ngg::error::{IpcError, IpcErrorCode};
use ngg::ipc::dispatch::{
    GrantSource, grant_repository_to_scope, remove_repository_grant,
    repository_identity_from_directory,
};
use ngg::local_agent_review_commands::{
    classify_local_agent_review_admission, classify_local_agent_review_operation_failure,
    start_admitted_local_agent_review,
};
use shared_errors::{AgentRunError, Error};
use shared_types::agent_runtime::AgentRunRequest;
use shared_types::local_agent_review::{
    LocalAgentReviewAvailability, LocalAgentReviewOutcome, StartLocalAgentReviewRequest,
};
use shared_types::{LocalPullRequestId as SharedLocalPullRequestId, LocalPullRequestRevisionOid};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use workspace_runtime::local_agent_review::LocalReviewer;

const REVIEW_ID: &str = "revocation-review";
const REVIEW_FILE: &str = "fixture.txt";
const FILE_MODE: i32 = 0o100644;
const REVIEW_OUTPUT: &str = r#"{"dependencyAudit":"Dependency status unknown.","apiAudit":"API change checked.","suggestions":[]}"#;

struct RevokingReviewer {
    identity: String,
    revoke: bool,
}

impl LocalReviewer for RevokingReviewer {
    fn review<'a>(
        &'a self,
        _request: AgentRunRequest,
    ) -> Pin<Box<dyn Future<Output = shared_errors::Result<Option<String>>> + Send + 'a>> {
        Box::pin(async move {
            if self.revoke {
                assert!(remove_repository_grant(&self.identity)?);
            }
            Ok(Some(REVIEW_OUTPUT.to_owned()))
        })
    }
}

struct CancellationFailureReviewer {
    identity: Option<String>,
    run_id: Mutex<Option<shared_types::agent_runtime::AgentRunId>>,
    cleanup_failure: bool,
}

impl LocalReviewer for CancellationFailureReviewer {
    fn review<'a>(
        &'a self,
        request: AgentRunRequest,
    ) -> Pin<Box<dyn Future<Output = shared_errors::Result<Option<String>>> + Send + 'a>> {
        Box::pin(async move {
            *self.run_id.lock().expect("run ID") = Some(request.run_id);
            if let Some(identity) = &self.identity {
                assert!(remove_repository_grant(identity)?);
            }
            let error = Error::AgentRun {
                reason: AgentRunError::StopUnconfirmed { run_id: request.run_id.to_hex() },
            };
            Err(if self.cleanup_failure {
                error.with_cleanup(Error::AgentRun { reason: AgentRunError::Persistence })
            } else {
                error
            })
        })
    }
}

fn review_commit(repository: &Repository, parent: Option<Oid>, content: &str) -> Oid {
    let blob = repository.blob(content.as_bytes()).expect("blob");
    let mut builder = repository.treebuilder(None).expect("tree builder");
    builder.insert(REVIEW_FILE, blob, FILE_MODE).expect("tree entry");
    let tree = repository.find_tree(builder.write().expect("tree id")).expect("tree");
    let parents = parent.map(|oid| vec![repository.find_commit(oid).expect("parent")]);
    let parents = parents.as_deref().unwrap_or(&[]);
    let parents = parents.iter().collect::<Vec<_>>();
    let signature =
        Signature::new("Fixture", "fixture@example.test", &Time::new(1, 0)).expect("signature");
    repository.commit(None, &signature, &signature, "fixture", &tree, &parents).expect("commit")
}

#[test]
fn admission_preserves_distinct_unavailable_states_and_unrelated_errors() {
    let repository = IpcError::from(Error::RepositoryNotFound { path: "/missing".into() });
    let worktree = IpcError::from(Error::WorktreeNotAWorkingTree {
        worktree_path: "/missing-worktree".to_owned(),
    });
    let unrelated = IpcError::from(Error::Validation { reason: "invalid input".to_owned() });
    assert!(matches!(
        classify_local_agent_review_admission(repository),
        Ok(LocalAgentReviewAvailability::RepositoryUnavailable)
    ));
    assert!(matches!(
        classify_local_agent_review_admission(worktree),
        Ok(LocalAgentReviewAvailability::WorktreeUnavailable)
    ));
    let error = classify_local_agent_review_admission(unrelated).expect_err("unrelated failure");
    assert_eq!(error.code, IpcErrorCode::Validation);
}

#[test]
fn review_operation_maps_only_identified_storage_failures() {
    let storage = IpcError::from(Error::Store {
        operation: "read",
        table: "local_agent_reviews".to_owned(),
        detail: "unavailable".to_owned(),
    });
    assert!(matches!(
        classify_local_agent_review_operation_failure(storage),
        Ok(LocalAgentReviewAvailability::StorageUnavailable)
    ));
    let migration = IpcError::from(Error::Migration { version_found: 1, version_expected: 2 });
    assert!(matches!(
        classify_local_agent_review_operation_failure(migration),
        Ok(LocalAgentReviewAvailability::StorageUnavailable)
    ));
    let repository = IpcError::from(Error::RepositoryNotFound { path: "/missing".into() });
    assert!(matches!(
        classify_local_agent_review_operation_failure(repository),
        Ok(LocalAgentReviewAvailability::RepositoryUnavailable)
    ));
    let identity = IpcError::from(Error::Validation { reason: "invalid identity".to_owned() });
    let error =
        classify_local_agent_review_operation_failure(identity).expect_err("identity failure");
    assert_eq!(error.code, IpcErrorCode::Validation);
    let repository_identity = IpcError::from(Error::RepositoryUriInvalid {
        input: "bad repository".to_owned(),
        reason: "invalid path",
    });
    let error = classify_local_agent_review_operation_failure(repository_identity)
        .expect_err("repository identity failure");
    assert_eq!(error.code, IpcErrorCode::RepositoryUriInvalid);
}

#[tokio::test]
async fn grant_revoked_during_review_blocks_post_review_read_and_report_save() {
    let repository_directory = tempfile::tempdir().expect("repository directory");
    let canonical = repository_directory.path().canonicalize().expect("canonical repository");
    let repository = Repository::init(&canonical).expect("repository");
    let base = review_commit(&repository, None, "old\n");
    let head = review_commit(&repository, Some(base), "new\n");
    let path = canonical.to_str().expect("repository path").to_owned();
    let created = git_engine::create_local_pull_request(
        &path,
        &git_engine::CreateLocalPullRequestRequest {
            id: git_engine::LocalPullRequestId::parse(REVIEW_ID).expect("review ID"),
            title: "review".to_owned(),
            base: base.to_string(),
            head: head.to_string(),
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("create review");
    let git_engine::CreateLocalPullRequestOutcome::Created(record) = created else {
        panic!("review creation refused")
    };
    let identity = repository_identity_from_directory(&canonical).expect("identity");
    let identity_text = identity.as_str().to_owned();
    grant_repository_to_scope(identity, &canonical, GrantSource::UserDialog).expect("grant");
    let store_directory = tempfile::tempdir().expect("store directory");
    let store = Arc::new(store::open_app_sql_store(store_directory.path()).expect("store"));
    let request = StartLocalAgentReviewRequest {
        repository_path: path.clone(),
        local_pull_request_id: SharedLocalPullRequestId::new(REVIEW_ID),
        expected_revision_oid: LocalPullRequestRevisionOid::new(record.revision_oid),
    };
    let available = start_admitted_local_agent_review(
        &RevokingReviewer { identity: identity_text.clone(), revoke: false },
        Arc::clone(&store),
        request.clone(),
    )
    .await
    .expect("available review");
    assert!(matches!(available, LocalAgentReviewOutcome::Available(_)));
    let error = start_admitted_local_agent_review(
        &RevokingReviewer { identity: identity_text, revoke: true },
        Arc::clone(&store),
        request,
    )
    .await
    .expect_err("revoked grant must refuse the report");
    assert_eq!(error.code, IpcErrorCode::RepositoryNotInSession);
    let saved = store::list_local_agent_reviews(&store, path, REVIEW_ID.to_owned(), i64::MIN)
        .await
        .expect("saved reports");
    assert_eq!(saved.len(), 1);
}

async fn assert_review_cancellation_error_preserved(revoke_grant: bool, cleanup_failure: bool) {
    let repository_directory = tempfile::tempdir().expect("repository directory");
    let canonical = repository_directory.path().canonicalize().expect("canonical repository");
    let repository = Repository::init(&canonical).expect("repository");
    let base = review_commit(&repository, None, "old\n");
    let head = review_commit(&repository, Some(base), "new\n");
    let path = canonical.to_str().expect("repository path").to_owned();
    let created = git_engine::create_local_pull_request(
        &path,
        &git_engine::CreateLocalPullRequestRequest {
            id: git_engine::LocalPullRequestId::parse(REVIEW_ID).expect("review ID"),
            title: "review".to_owned(),
            base: base.to_string(),
            head: head.to_string(),
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("create review");
    let git_engine::CreateLocalPullRequestOutcome::Created(record) = created else {
        panic!("review creation refused")
    };
    let identity = repository_identity_from_directory(&canonical).expect("identity");
    let identity_text = identity.as_str().to_owned();
    grant_repository_to_scope(identity, &canonical, GrantSource::UserDialog).expect("grant");
    let store_directory = tempfile::tempdir().expect("store directory");
    let store = Arc::new(store::open_app_sql_store(store_directory.path()).expect("store"));
    let request = StartLocalAgentReviewRequest {
        repository_path: path.clone(),
        local_pull_request_id: SharedLocalPullRequestId::new(REVIEW_ID),
        expected_revision_oid: LocalPullRequestRevisionOid::new(record.revision_oid),
    };
    let reviewer = CancellationFailureReviewer {
        identity: revoke_grant.then_some(identity_text.clone()),
        run_id: Mutex::new(None),
        cleanup_failure,
    };
    let error = start_admitted_local_agent_review(&reviewer, store, request)
        .await
        .expect_err("cancellation failure must survive admission checks");
    let submitted = reviewer.run_id.lock().expect("run ID").expect("submitted review");
    assert_eq!(error.code, IpcErrorCode::AgentRunStopUnconfirmed);
    assert!(error.message.contains(&submitted.to_hex()));
    let source = error.source.as_deref().expect("retained cancellation error");
    assert!(matches!(
        source.root_cause(),
        Error::AgentRun { reason: AgentRunError::StopUnconfirmed { run_id } }
            if run_id == &submitted.to_hex()
    ));
    assert_eq!(source.cleanup().is_some(), cleanup_failure);
    if let Some(cleanup) = source.cleanup() {
        assert!(matches!(cleanup, Error::AgentRun { reason: AgentRunError::Persistence }));
    }
    assert_eq!(error.message, source.to_string());
    let serialized = serde_json::to_value(&error).expect("serialized cancellation error");
    assert_eq!(
        serialized["code"],
        serde_json::to_value(IpcErrorCode::AgentRunStopUnconfirmed).expect("serialized error code")
    );
    assert_eq!(serialized["message"], error.message);
    if !revoke_grant {
        assert!(remove_repository_grant(&identity_text).expect("remove grant"));
    }
}

#[tokio::test]
async fn review_cancellation_failure_preserves_run_id() {
    assert_review_cancellation_error_preserved(false, false).await;
    assert_review_cancellation_error_preserved(false, true).await;
}

#[tokio::test]
async fn review_cancellation_failure_survives_revoked_grant() {
    assert_review_cancellation_error_preserved(true, false).await;
    assert_review_cancellation_error_preserved(true, true).await;
}

struct StorageFailureReviewer;

impl LocalReviewer for StorageFailureReviewer {
    fn review<'a>(
        &'a self,
        _request: AgentRunRequest,
    ) -> Pin<Box<dyn Future<Output = shared_errors::Result<Option<String>>> + Send + 'a>> {
        Box::pin(async move {
            Err(Error::Store {
                operation: "read",
                table: "agent_runs".to_owned(),
                detail: "unavailable".to_owned(),
            })
        })
    }
}

#[tokio::test]
async fn reviewer_storage_failure_maps_to_storage_unavailable() {
    let repository_directory = tempfile::tempdir().expect("repository directory");
    let canonical = repository_directory.path().canonicalize().expect("canonical repository");
    let repository = Repository::init(&canonical).expect("repository");
    let base = review_commit(&repository, None, "old\n");
    let head = review_commit(&repository, Some(base), "new\n");
    let path = canonical.to_str().expect("repository path").to_owned();
    let created = git_engine::create_local_pull_request(
        &path,
        &git_engine::CreateLocalPullRequestRequest {
            id: git_engine::LocalPullRequestId::parse(REVIEW_ID).expect("review ID"),
            title: "review".to_owned(),
            base: base.to_string(),
            head: head.to_string(),
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("create review");
    let git_engine::CreateLocalPullRequestOutcome::Created(record) = created else {
        panic!("review creation refused")
    };
    let identity = repository_identity_from_directory(&canonical).expect("identity");
    let identity_text = identity.as_str().to_owned();
    grant_repository_to_scope(identity, &canonical, GrantSource::UserDialog).expect("grant");
    let store_directory = tempfile::tempdir().expect("store directory");
    let store = Arc::new(store::open_app_sql_store(store_directory.path()).expect("store"));
    let outcome = start_admitted_local_agent_review(
        &StorageFailureReviewer,
        store,
        StartLocalAgentReviewRequest {
            repository_path: path,
            local_pull_request_id: SharedLocalPullRequestId::new(REVIEW_ID),
            expected_revision_oid: LocalPullRequestRevisionOid::new(record.revision_oid),
        },
    )
    .await
    .expect("storage failure is a typed unavailable state");
    assert!(matches!(
        outcome,
        LocalAgentReviewOutcome::Unavailable(LocalAgentReviewAvailability::StorageUnavailable)
    ));
    assert!(remove_repository_grant(&identity_text).expect("remove grant"));
}
