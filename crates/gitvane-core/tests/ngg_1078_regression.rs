use gitvane_core::review_drafts::save_review_draft_impl;
use gitvane_core::stack_convert::{stack_to_stored, stack_with_import_to_dto};
use gitvane_core::stack_submission_sources::persist_observed_sources;
use shared_errors::{Error, Result, StackRejection};
use shared_types::DiffSide;
use shared_types::STACK_SCHEMA_VERSION;
use shared_types::review_draft_ipc::{
    AnchorStateDto, DraftCommentDto, ReviewDraftVerdictDto, SaveReviewDraftRequest,
};
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use store::{
    CommitOid, StackEdgeRecord, StackNodeRecord, StackProvenanceRecord,
    StackProviderBindingDetails, StackRecord, StoredProviderKind, StoredProviderRequestState,
};

const EXCESS_COMMENT_COUNT: usize = 1;
const INVALID_ID: &str = "invalid record id";
const OID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const NEWER_OID: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const STACK_ID: &str = "stack-1078";
const REPOSITORY_IDENTITY: &str = "repository-1078";
const BRANCH: &str = "feature";
const TRUNK: &str = "main";
const INITIAL_TIMESTAMP: i64 = 1;
const SOURCE_TIMESTAMP: i64 = 2;
const COMMENT_LINE: i32 = 1;
const CHANGE_REQUEST_NUMBER: i64 = 1;
static INTERLEAVE_STORE: OnceLock<Arc<store::SqlStore>> = OnceLock::new();

fn decode_after_newer_stack_write(stored: store::StackWithImport) -> Result<shared_types::Stack> {
    let interleave = INTERLEAVE_STORE.get().expect("interleave store");
    let mut newer = stored.stack.clone();
    newer.nodes[0].tip_oid = CommitOid::parse(NEWER_OID)?;
    newer.updated_at_unix_ms = SOURCE_TIMESTAMP;
    let runtime = tokio::runtime::Handle::current();
    tokio::task::block_in_place(|| runtime.block_on(interleave.write_stack(newer)))?;
    stack_with_import_to_dto(stored)
}

#[tokio::test]
async fn oversized_draft_comments_are_refused_before_record_conversion() {
    let directory = tempfile::tempdir().expect("fixture directory");
    let sql = store::open_app_sql_store(directory.path()).expect("fixture store");
    let comment = DraftCommentDto {
        id: INVALID_ID.to_string(),
        review_draft_id: INVALID_ID.to_string(),
        path: "src/lib.rs".to_string(),
        side: DiffSide::New,
        subject: shared_types::provider::ProviderThreadSubject::Line,
        line_start: COMMENT_LINE,
        line_end: COMMENT_LINE,
        context_hash: String::new(),
        body: String::new(),
        anchor_head_oid: OID.to_string(),
        anchor_state: AnchorStateDto::Fresh,
        updated_at: INITIAL_TIMESTAMP,
    };
    let comment_count = usize::try_from(store::MAX_DRAFT_COMMENTS_PER_DRAFT)
        .expect("comment ceiling")
        + EXCESS_COMMENT_COUNT;
    let request = SaveReviewDraftRequest {
        id: INVALID_ID.to_string(),
        pull_request_id: INVALID_ID.to_string(),
        local_repository_id: INVALID_ID.to_string(),
        worktree_id: None,
        base_oid: OID.to_string(),
        head_oid: OID.to_string(),
        verdict: ReviewDraftVerdictDto::Pending,
        body: String::new(),
        updated_at: INITIAL_TIMESTAMP,
        comments: vec![comment; comment_count],
    };

    let error = save_review_draft_impl(&sql, request).await.expect_err("oversized draft refused");
    match error {
        Error::Validation { reason } => {
            assert!(reason.contains("review draft comment count exceeds the store ceiling"));
        }
        other => panic!("unexpected error: {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn source_persistence_refuses_a_stack_changed_after_its_read() {
    let directory = tempfile::tempdir().expect("fixture directory");
    let sql = Arc::new(store::open_app_sql_store(directory.path()).expect("fixture store"));
    let oid = CommitOid::parse(OID).expect("oid");
    let initial = StackRecord {
        id: STACK_ID.to_string(),
        repository_identity: REPOSITORY_IDENTITY.to_string(),
        trunk_branch: TRUNK.to_string(),
        display_name: None,
        schema_version: i32::try_from(STACK_SCHEMA_VERSION).expect("schema version"),
        provenance: StackProvenanceRecord::Native,
        nodes: vec![StackNodeRecord {
            branch_name: BRANCH.to_string(),
            tip_oid: oid.clone(),
            provider_binding: Some(StackProviderBindingDetails {
                provider: StoredProviderKind::GitHub,
                account_id: "account-1078".to_string(),
                remote_repository_id: "remote-1078".to_string(),
                source_repository_id: None,
                change_request_number: CHANGE_REQUEST_NUMBER,
                last_seen_head_oid: oid,
                target_branch: TRUNK.to_string(),
                state: StoredProviderRequestState::Open,
            }),
        }],
        edges: vec![StackEdgeRecord {
            child_branch: BRANCH.to_string(),
            parent_branch: TRUNK.to_string(),
            fork_oid: CommitOid::parse(OID).expect("fork oid"),
            primary: true,
        }],
        native_chain_overrides: Vec::new(),
        frozen_branches: Vec::new(),
        created_at_unix_ms: INITIAL_TIMESTAMP,
        updated_at_unix_ms: INITIAL_TIMESTAMP,
    };
    sql.write_stack(initial).await.expect("initial stack");
    let stored = sql
        .load_stack_with_import(STACK_ID.to_string(), REPOSITORY_IDENTITY.to_string())
        .await
        .expect("stack lookup")
        .expect("stack present");
    let stack = stack_with_import_to_dto(stored).expect("stack dto");
    let mut enriched = stack.clone();
    enriched.nodes[0].provider_binding.as_mut().expect("bound node").source_repository_id =
        Some("fork-1078".to_string());
    INTERLEAVE_STORE.set(Arc::clone(&sql)).map_err(|_| ()).expect("interleave store set");

    let error = persist_observed_sources(
        &sql,
        &stack,
        &enriched,
        decode_after_newer_stack_write,
        SOURCE_TIMESTAMP,
    )
    .await
    .expect_err("stale source update refused");
    assert!(matches!(
        error,
        Error::Stack { reason: StackRejection::StackSubmissionPreviewStale { .. } }
    ));
    let persisted = sql
        .load_stack_with_import(STACK_ID.to_string(), REPOSITORY_IDENTITY.to_string())
        .await
        .expect("latest stack lookup")
        .expect("latest stack present");
    assert_eq!(persisted.stack.nodes[0].tip_oid, CommitOid::parse(NEWER_OID).expect("new oid"));
    assert_eq!(
        persisted.stack.nodes[0].provider_binding.as_ref().expect("binding").source_repository_id,
        None
    );
}

struct SubmissionProviderFixture;

impl gitvane_core::stack_submission::SubmissionProvider for SubmissionProviderFixture {
    fn accounts(
        &self,
    ) -> gitvane_core::provider_commands::ProviderFuture<
        '_,
        shared_types::provider::ProviderAccountListing,
    > {
        Box::pin(async {
            Ok(shared_types::provider::ProviderAccountListing {
                accounts: Vec::new(),
                unavailable: Vec::new(),
            })
        })
    }

    fn connection<'a>(
        &'a self,
        _id: &'a str,
    ) -> gitvane_core::provider_commands::ProviderFuture<
        'a,
        Arc<dyn gitvane_core::stack_submission::SubmissionConnection>,
    > {
        Box::pin(async {
            Err(Error::Validation { reason: PROVIDER_CONNECTION_UNEXPECTED.to_string() })
        })
    }

    fn report_credential_warning(&self, warning: String) {
        eprintln!("{warning}");
    }
}

struct SubmissionCredentialFixture;

impl git_engine::CredentialSource for SubmissionCredentialFixture {
    fn credential(
        &self,
        request: &git_engine::CredentialRequest,
    ) -> Result<git_engine::GitCredential> {
        Err(Error::MissingCredential {
            host: request.remote().host().to_string(),
            username: request.username_from_url().map(str::to_string),
        })
    }
}

struct SubmissionRepositoryCredentials;

impl git_engine::RepositoryCredentials for SubmissionRepositoryCredentials {
    fn for_repository(
        &self,
        _repository: &std::path::Path,
    ) -> Arc<dyn git_engine::CredentialSource> {
        Arc::new(SubmissionCredentialFixture)
    }
}

struct SubmissionJobContext;

impl gitvane_core::stack_commands::StackJobContext for SubmissionJobContext {
    fn cancellation_requested(&self) -> Result<bool> {
        Ok(false)
    }

    fn complete_safe_point_cancellation(&self) -> Result<()> {
        Ok(())
    }
}

const PROVIDER_CONNECTION_UNEXPECTED: &str = "unbound submission requested a provider connection";
const SUBMISSION_TRUNK: &str = "main";
const SUBMISSION_BRANCH: &str = "stack/topic";
const SUBMISSION_STACK_ID: &str = "shared-submission";
const SUBMISSION_ACTION_COUNT: usize = 1;
const SUBMISSION_JOB_SEQUENCE: u32 = 1;
const SUBMISSION_COMMIT_MESSAGE: &str = "fixture";
const SUBMISSION_USER_NAME: &str = "Fixture";
const SUBMISSION_USER_EMAIL: &str = "fixture@example.test";

fn submission_git(path: &std::path::Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .args(["-c", "commit.gpgsign=false", "-C"])
        .arg(path)
        .args(args)
        .output()
        .expect("git invocation");
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8(output.stdout).expect("git output is UTF-8").trim().to_string()
}

#[tokio::test(flavor = "multi_thread")]
async fn shared_stack_submission_pushes_and_journals_without_tauri() {
    use gitvane_core::stack_submission::{
        SubmissionProvider, confirm_stack_submission_impl, preview_stack_submission_impl,
    };
    use shared_types::{
        JobId, Stack, StackEdge, StackId, StackNode, StackProvenance, StackSubmissionOutcome,
        StackSubmissionPreviewRequest,
    };

    let directory = tempfile::tempdir().expect("fixture directory");
    let local = directory.path().join("local");
    let remote = directory.path().join("remote.git");
    std::fs::create_dir(&local).expect("local directory");
    std::fs::create_dir(&remote).expect("remote directory");
    submission_git(&remote, &["init", "--bare"]);
    submission_git(&local, &["init", "-b", SUBMISSION_TRUNK]);
    submission_git(&local, &["config", "user.name", SUBMISSION_USER_NAME]);
    submission_git(&local, &["config", "user.email", SUBMISSION_USER_EMAIL]);
    std::fs::write(local.join("main.txt"), SUBMISSION_TRUNK).expect("trunk file");
    submission_git(&local, &["add", "."]);
    submission_git(&local, &["commit", "-m", SUBMISSION_COMMIT_MESSAGE]);
    let trunk_oid = submission_git(&local, &["rev-parse", "HEAD"]);
    submission_git(&local, &["remote", "add", "origin", remote.to_str().expect("remote path")]);
    submission_git(&local, &["push", "origin", SUBMISSION_TRUNK]);
    submission_git(&local, &["checkout", "-b", SUBMISSION_BRANCH]);
    std::fs::write(local.join("topic.txt"), SUBMISSION_BRANCH).expect("topic file");
    submission_git(&local, &["add", "."]);
    submission_git(&local, &["commit", "-m", SUBMISSION_COMMIT_MESSAGE]);
    let tip_oid = submission_git(&local, &["rev-parse", "HEAD"]);
    submission_git(&local, &["checkout", SUBMISSION_TRUNK]);

    let identity = git_engine::repository_identity(local.to_str().expect("local path"))
        .expect("repository identity")
        .to_str()
        .expect("identity path")
        .to_string();
    let stack = Stack {
        id: StackId::new(SUBMISSION_STACK_ID.to_string()),
        repository_identity: identity.clone(),
        trunk_branch: SUBMISSION_TRUNK.to_string(),
        display_name: None,
        schema_version: shared_types::STACK_SCHEMA_VERSION,
        provenance: StackProvenance::Native {},
        nodes: vec![StackNode {
            branch_name: SUBMISSION_BRANCH.to_string(),
            tip_oid: tip_oid.clone(),
            provider_binding: None,
        }],
        edges: vec![StackEdge {
            child_branch: SUBMISSION_BRANCH.to_string(),
            parent_branch: SUBMISSION_TRUNK.to_string(),
            fork_oid: trunk_oid,
            primary: true,
        }],
        native_chain_overrides: Vec::new(),
        frozen_branches: Vec::new(),
    };
    let store = Arc::new(store::open_app_sql_store(directory.path()).expect("submission store"));
    store
        .write_stack(
            stack_to_stored(&stack, INITIAL_TIMESTAMP, INITIAL_TIMESTAMP).expect("stack record"),
        )
        .await
        .expect("stored stack");
    let provider: Arc<dyn SubmissionProvider> = Arc::new(SubmissionProviderFixture);
    let credentials: Arc<dyn git_engine::RepositoryCredentials> =
        Arc::new(SubmissionRepositoryCredentials);
    let preview_path = local.clone();
    let preview_identity = PathBuf::from(&identity);
    let preview_store = Arc::clone(&store);
    let preview_provider = Arc::clone(&provider);
    let preview_credentials = Arc::clone(&credentials);
    let preview = tokio::task::spawn_blocking(move || {
        preview_stack_submission_impl(
            &preview_store,
            preview_provider.as_ref(),
            preview_credentials.as_ref(),
            &preview_identity,
            StackSubmissionPreviewRequest {
                repo_path: preview_path.to_str().expect("preview path").to_string(),
                stack_id: StackId::new(SUBMISSION_STACK_ID.to_string()),
                root_branch: None,
            },
        )
    })
    .await
    .expect("preview task")
    .expect("submission preview");
    assert_eq!(preview.planned_actions.len(), SUBMISSION_ACTION_COUNT);
    let job =
        JobId { query_key: SUBMISSION_STACK_ID.to_string(), sequence: SUBMISSION_JOB_SEQUENCE };
    let confirm_path = local.clone();
    let confirm_store = Arc::clone(&store);
    let receipt = tokio::task::spawn_blocking(move || {
        confirm_stack_submission_impl(
            &confirm_path,
            confirm_store,
            provider,
            credentials,
            preview,
            job,
            &SubmissionJobContext,
        )
    })
    .await
    .expect("confirmation task")
    .expect("confirmation result");
    assert_eq!(receipt.outcome, StackSubmissionOutcome::Completed);
    assert_eq!(
        submission_git(&remote, &["rev-parse", "--verify", "refs/heads/stack/topic"]),
        tip_oid
    );
    let operation = store
        .find_stack_operation(
            store::RecordId::parse(receipt.operation_id.as_str()).expect("operation id"),
            identity,
        )
        .await
        .expect("stored operation")
        .expect("operation exists");
    assert_eq!(operation.state, store::StackOperationStateRecord::Completed);
    assert_eq!(operation.steps.len(), SUBMISSION_ACTION_COUNT);
    assert_eq!(operation.steps[0].state, store::StoredStackStepState::Applied);
}

#[test]
fn bound_stack_submission_selects_only_the_push_remote_on_the_provider_port() {
    use gitvane_core::provider_adapter::Adapter;
    use gitvane_core::stack_submission::{
        BoundRepositories, BoundRepository, SubmissionConnection, submission_push_remote,
    };
    use providers::contract::auth::{ApiToken, AuthScheme, BoundCredential};
    use providers::contract::identity::{
        AccountId, AccountScope, Deployment, ProviderInstance, ProviderKind, RemoteRepositoryId,
        RepositoryIdentity, RepositoryLocator,
    };
    use providers::transport::origin::InstanceOrigin;
    use providers::transport::{ApiClient, ReqwestTransport};
    use shared_types::provider::ProviderRequestState;
    use shared_types::{
        ProviderRepositoryKey, Stack, StackId, StackNode, StackProvenance, StackProviderBinding,
    };

    const HOST: &str = "git.example.test";
    const FULL_PATH: &str = "group/project";
    const BOUND_WEB_ORIGIN: &str = "https://git.example.test:8443";
    const BOUND_API_ORIGIN: &str = "https://git.example.test:8443/api/v4";
    const MATCHING_PUSH_URL: &str = "https://git.example.test:8443/group/project.git";
    const OTHER_PUSH_URL: &str = "https://git.example.test:9443/group/project.git";
    const MATCHING_REMOTE: &str = "origin";
    const OTHER_REMOTE: &str = "other-instance";
    const ACCOUNT: &str = "account-1260";
    const REMOTE_ID: &str = "remote-1260";
    const TOKEN: &str = "fixture-token";
    const CHANGE_REQUEST_NUMBER: u64 = 1;

    struct Connection {
        adapter: Adapter,
    }

    impl SubmissionConnection for Connection {
        fn adapter(&self) -> &Adapter {
            &self.adapter
        }
    }

    let directory = tempfile::tempdir().expect("fixture directory");
    let repository = git2::Repository::init(directory.path()).expect("fixture repository");
    repository.remote(MATCHING_REMOTE, MATCHING_PUSH_URL).expect("bound remote");
    repository.remote(OTHER_REMOTE, OTHER_PUSH_URL).expect("other instance remote");

    let instance = ProviderInstance::new(
        ProviderKind::GitLab,
        Deployment::SelfHosted,
        InstanceOrigin::parse(BOUND_API_ORIGIN).expect("API origin"),
        InstanceOrigin::parse(BOUND_WEB_ORIGIN).expect("web origin"),
    );
    let scope = AccountScope::new(instance, AccountId::new(ACCOUNT).expect("account"));
    let credential = BoundCredential::new(
        scope.clone(),
        scope.instance().origin().clone(),
        AuthScheme::default_for(ProviderKind::GitLab),
        ApiToken::new(TOKEN).expect("token"),
    )
    .expect("bound credential");
    let transport = ReqwestTransport::new(Default::default()).expect("transport");
    let adapter = Adapter::for_kind(
        ProviderKind::GitLab,
        ApiClient::new(credential, Arc::new(transport)).expect("API client"),
    )
    .expect("adapter");
    let identity = RepositoryIdentity::new(
        scope,
        RemoteRepositoryId::new(REMOTE_ID).expect("remote repository id"),
        RepositoryLocator::parse(FULL_PATH).expect("repository locator"),
    );
    let binding = StackProviderBinding {
        provider: ProviderKind::GitLab,
        account_id: ACCOUNT.to_string(),
        remote_repository_id: REMOTE_ID.to_string(),
        source_repository_id: None,
        change_request_number: CHANGE_REQUEST_NUMBER,
        last_seen_head_oid: OID.to_string(),
        target_branch: SUBMISSION_TRUNK.to_string(),
        state: ProviderRequestState::Open,
    };
    let stack = Stack {
        id: StackId::new(STACK_ID.to_string()),
        repository_identity: directory.path().to_str().expect("repository path").to_string(),
        trunk_branch: SUBMISSION_TRUNK.to_string(),
        display_name: None,
        schema_version: STACK_SCHEMA_VERSION,
        provenance: StackProvenance::Native {},
        nodes: vec![StackNode {
            branch_name: SUBMISSION_BRANCH.to_string(),
            tip_oid: OID.to_string(),
            provider_binding: Some(binding),
        }],
        edges: Vec::new(),
        native_chain_overrides: Vec::new(),
        frozen_branches: Vec::new(),
    };
    let mut repositories = BoundRepositories::new();
    repositories.insert(
        (
            ACCOUNT.to_string(),
            ProviderRepositoryKey {
                provider: ProviderKind::GitLab,
                remote_repository_id: REMOTE_ID.to_string(),
            },
        ),
        BoundRepository {
            connection: Arc::new(Connection { adapter }),
            identity,
            host: HOST.to_string(),
            full_path: FULL_PATH.to_string(),
        },
    );
    let path = directory.path().to_str().expect("repository path");

    assert_eq!(
        submission_push_remote(path, &stack, &repositories).expect("matching provider remote"),
        MATCHING_REMOTE
    );

    repository.remote_delete(MATCHING_REMOTE).expect("remove bound remote");
    let result = submission_push_remote(path, &stack, &repositories);
    assert!(matches!(
        result,
        Err(Error::Stack { reason: StackRejection::StackSubmissionPreviewStale { .. } })
    ));
}
