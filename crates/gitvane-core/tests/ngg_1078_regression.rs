use gitvane_core::stack_convert::stack_with_import_to_dto;
use gitvane_core::stack_submission_sources::persist_observed_sources;
use shared_errors::{Error, Result, StackRejection};
use shared_types::STACK_SCHEMA_VERSION;
use std::sync::{Arc, OnceLock};
use store::{
    CommitOid, StackEdgeRecord, StackNodeRecord, StackProvenanceRecord,
    StackProviderBindingDetails, StackRecord, StoredProviderKind, StoredProviderRequestState,
};

const OID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const NEWER_OID: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const STACK_ID: &str = "stack-1078";
const REPOSITORY_IDENTITY: &str = "repository-1078";
const BRANCH: &str = "feature";
const TRUNK: &str = "main";
const INITIAL_TIMESTAMP: i64 = 1;
const SOURCE_TIMESTAMP: i64 = 2;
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

const SUBMISSION_TRUNK: &str = "main";
const SUBMISSION_BRANCH: &str = "stack/topic";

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
    use providers::transport::{ApiClient, ReqwestTransport, SpendCaller};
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
        ApiClient::new(credential, Arc::new(transport), SpendCaller::ManualRefresh)
            .expect("API client"),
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
