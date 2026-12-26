use git_engine::{CredentialRequest, CredentialSource, GitCredential};
use git_fixtures::commit_blob_tree;
#[path = "common/guarded_transport_execution.rs"]
mod guarded_transport_execution;
use guarded_transport_execution::execute_transport;
use shared_errors::Error;
use shared_types::{
    FetchRequest, JobId, PullPolicy, PullRequest, PullStatus, PushRequest, SubmoduleAddRequest,
};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::reads::{ReadOperation, ReadServices, execute_read};
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};
use workspace_runtime::transport::TransportOperation;

const CONFIRMED_OID_HEX_BYTES: usize = 40;
const OVERSIZED_OID_HEX_BYTES: usize = CONFIRMED_OID_HEX_BYTES + 1;

#[derive(Default)]
struct Credentials(AtomicUsize);
impl CredentialSource for Credentials {
    fn credential(&self, request: &CredentialRequest) -> Result<GitCredential, Error> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Err(Error::MissingCredential {
            host: request.remote().host().to_string(),
            username: request.username_from_url().map(str::to_owned),
        })
    }
}
fn bare_commit(repo: &git2::Repository, parent: Option<git2::Oid>, body: &str) -> git2::Oid {
    let signature = git_fixtures::signature("Fixture", "fixture@example.test");
    let parents: Vec<_> = parent.into_iter().collect();
    let files = [("file.txt", body)];
    commit_blob_tree(repo, Some("refs/heads/main"), &parents, &files, body, &signature)
}

#[tokio::test]
async fn transport_uses_injected_credentials_and_real_bare_remote_effects() {
    let root = tempfile::tempdir().unwrap();
    let remote = git2::Repository::init_bare(root.path().join("remote.git")).unwrap();
    let initial = bare_commit(&remote, None, "initial\n");
    remote.set_head("refs/heads/main").unwrap();
    let path = root.path().join("local");
    let local = git2::Repository::clone(remote.path().to_str().unwrap(), &path).unwrap();
    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(
            repository_identity_from_directory(&path).unwrap(),
            &path,
            GrantSource::UserDialog,
        )
        .unwrap();
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let credentials = Arc::new(Credentials::default());
    let entries = execute_read(
        scope.clone(),
        &scheduler,
        ReadServices::default(),
        path.clone(),
        ReadOperation::Remotes {},
        None,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .await
    .unwrap()
    .into_list_remotes()
    .unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].name, "origin");
    let advanced = bare_commit(&remote, Some(initial), "remote\n");
    let fetch = TransportOperation::Fetch {
        request: FetchRequest {
            remote_name: "origin".into(),
            refspecs: vec!["+refs/heads/main:refs/remotes/origin/main".into()],
            prune: false,
            download_tags: false,
        },
    };
    let fetched = execute_transport(
        scope.clone(),
        &scheduler,
        path.clone(),
        fetch.clone(),
        credentials.clone(),
        None,
    )
    .await
    .unwrap();
    assert!(fetched.matches(&fetch));
    assert_eq!(fetched.into_fetch_remote().unwrap().updates.len(), 1);
    assert_eq!(local.refname_to_id("refs/remotes/origin/main").unwrap(), advanced);
    let pull = execute_transport(
        scope.clone(),
        &scheduler,
        path.clone(),
        TransportOperation::Pull {
            request: PullRequest {
                target: None,
                expected_branch: None,
                policy: PullPolicy::FastForwardOnly,
            },
        },
        credentials.clone(),
        Some(JobId { query_key: "pull".into(), sequence: 1 }),
    )
    .await
    .unwrap()
    .into_pull_branch()
    .unwrap();
    assert_eq!(pull.status, PullStatus::FastForwarded);
    assert_eq!(local.head().unwrap().target().unwrap(), advanced);
    let next = bare_commit(&local, Some(advanced), "local\n");
    let push = TransportOperation::Push {
        request: PushRequest {
            remote_name: "origin".into(),
            branch_name: "main".into(),
            lfs_allowed: Vec::new(),
        },
    };
    execute_transport(scope.clone(), &scheduler, path.clone(), push, credentials.clone(), None)
        .await
        .unwrap();
    assert_eq!(remote.refname_to_id("refs/heads/main").unwrap(), next);
    let denied = execute_transport(
        Arc::new(RepositoryScope::default()),
        &scheduler,
        path,
        fetch,
        credentials.clone(),
        None,
    )
    .await;
    assert!(matches!(denied, Err(Error::RepositoryNotInSession { .. })));
    assert_eq!(
        credentials.0.load(Ordering::SeqCst),
        0,
        "file transport must not request credentials"
    );
}

#[test]
fn transport_wire_has_no_credential_or_command_escape() {
    for value in [
        serde_json::json!({"operation":"fetch","parameters":{"request":{"remoteName":"origin","refspecs":[],"prune":false,"downloadTags":false},"credentials":"secret"}}),
        serde_json::json!({"operation":"shell","parameters":{}}),
    ] {
        assert!(serde_json::from_value::<TransportOperation>(value).is_err());
    }
}

#[test]
fn delete_remote_branch_wire_rejects_unbounded_and_non_hex_confirmation_oids() {
    let request = shared_types::DeleteRemoteBranchRequest {
        remote_name: "origin".to_owned(),
        branch_name: "topic".to_owned(),
        expected_remote_oid: Some("1234567890abcdef1234567890abcdef12345678".to_owned()),
    };
    let operation = TransportOperation::DeleteRemoteBranch { request: request.clone() };
    let wire = serde_json::to_value(operation).expect("bounded deletion wire");
    assert_eq!(wire["operation"], "deleteRemoteBranch");
    let mut without_lease = wire.clone();
    without_lease["parameters"]["request"]["expectedRemoteOid"] = serde_json::Value::Null;
    assert!(serde_json::from_value::<TransportOperation>(without_lease).is_ok());
    let mut invalid = wire;
    invalid["parameters"]["request"]["expectedRemoteOid"] =
        serde_json::json!("z".repeat(CONFIRMED_OID_HEX_BYTES));
    assert!(serde_json::from_value::<TransportOperation>(invalid.clone()).is_err());
    invalid["parameters"]["request"]["expectedRemoteOid"] =
        serde_json::json!("a".repeat(OVERSIZED_OID_HEX_BYTES));
    assert!(serde_json::from_value::<TransportOperation>(invalid).is_err());
    let outcome = workspace_runtime::transport::TransportResult::DeleteRemoteBranch(
        shared_types::DeleteRemoteBranchOutcome {
            remote_name: request.remote_name,
            branch_name: request.branch_name,
            deleted_remote_oid: request.expected_remote_oid.unwrap(),
            warnings: vec![],
        },
    );
    assert!(outcome.clone().into_delete_remote_branch().is_ok());
    assert!(outcome.into_push_branch().is_err());
}

#[tokio::test]
async fn a_submodule_add_runs_through_the_guarded_transport() {
    let root = tempfile::tempdir().unwrap();
    let source_path = root.path().canonicalize().unwrap().join("source");
    let source = git2::Repository::init(&source_path).unwrap();
    let head = bare_commit(&source, None, "library\n");
    source.set_head("refs/heads/main").unwrap();
    let path = root.path().join("parent");
    let parent = git2::Repository::init(&path).unwrap();
    bare_commit(&parent, None, "parent\n");
    parent.set_head("refs/heads/main").unwrap();
    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(
            repository_identity_from_directory(&path).unwrap(),
            &path,
            GrantSource::UserDialog,
        )
        .unwrap();
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let add = TransportOperation::AddSubmodule {
        request: SubmoduleAddRequest {
            url: source_path.to_str().unwrap().to_owned(),
            path: "vendor/lib".to_owned(),
            branch: Some("main".to_owned()),
            resolved_url: None,
        },
    };
    let wire = serde_json::to_string(&add).unwrap();
    let decoded: TransportOperation = serde_json::from_str(&wire).unwrap();
    let credentials = Arc::new(Credentials::default());

    let added = execute_transport(
        scope.clone(),
        &scheduler,
        path.clone(),
        decoded,
        credentials.clone(),
        None,
    )
    .await
    .unwrap();

    assert!(added.matches(&add));
    let index = git2::Repository::open(&path).unwrap().index().unwrap();
    assert_eq!(index.get_path(std::path::Path::new("vendor/lib"), 0).unwrap().id, head);
    let again = execute_transport(scope, &scheduler, path, add, credentials.clone(), None).await;
    assert!(matches!(again, Err(Error::Validation { .. })));
    assert_eq!(credentials.0.load(Ordering::SeqCst), 0);
}
