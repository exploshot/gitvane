use std::os::unix::fs::symlink;
use std::path::Path;
use std::sync::Arc;

use git2::{Repository, Signature};
use shared_types::preview::{
    PREVIEW_SCHEMA_VERSION, PreviewCapabilities, PreviewCommand, PreviewIdentity, PreviewPhase,
    PreviewProposal, PreviewProposalLayer, PreviewReadiness, PreviewSessionOutcome,
    PreviewStartAuthorization, PreviewStopReason, PreviewUnavailable,
};
use shared_types::repository_configuration::ConfigurationScope;
use store::open_app_sql_store;
use workspace_runtime::preview::{
    PreviewService, prepare_preview_workspace, prepare_preview_workspace_recorded,
};

const IMAGE: &str = "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const FIRST_CONTENT: &str = "first revision\n";
const SECOND_CONTENT: &str = "active revision\n";
const REGISTRATION_REFUSED: &str = "registration refused";

fn commit(repository: &Repository, root: &Path, content: &str) -> git2::Oid {
    let file = root.join("web/index.html");
    std::fs::create_dir_all(file.parent().expect("parent")).expect("web directory");
    std::fs::write(&file, content).expect("worktree content");
    let mut index = repository.index().expect("index");
    index.add_path(Path::new("web/index.html")).expect("stage");
    let tree_id = index.write_tree().expect("tree id");
    index.write().expect("index write");
    let tree = repository.find_tree(tree_id).expect("tree");
    let signature = Signature::now("Preview Test", "preview@gitvane.invalid").expect("signature");
    let parent = repository.head().ok().and_then(|head| head.peel_to_commit().ok());
    match parent {
        Some(parent) => repository
            .commit(Some("HEAD"), &signature, &signature, "revision", &tree, &[&parent])
            .expect("commit"),
        None => repository
            .commit(Some("HEAD"), &signature, &signature, "revision", &tree, &[])
            .expect("commit"),
    }
}

fn proposal() -> PreviewProposal {
    PreviewProposal {
        schema_version: PREVIEW_SCHEMA_VERSION,
        project_root: "web".to_owned(),
        image: IMAGE.to_owned(),
        toolchain: "node20".to_owned(),
        install: PreviewCommand { executable: "npm".to_owned(), args: vec!["ci".to_owned()] },
        start: PreviewCommand { executable: "npm".to_owned(), args: vec!["run".to_owned()] },
        readiness: PreviewReadiness { port: 3000, route: "/health".to_owned() },
        capabilities: PreviewCapabilities { browser: true, screenshots: true, interaction: false },
        requirements: Vec::new(),
    }
}

fn put_proposal(
    store: &store::SqlStore,
    identity: PreviewIdentity,
    proposal: PreviewProposal,
) -> shared_errors::Result<()> {
    let layers = vec![PreviewProposalLayer {
        scope: ConfigurationScope::Repository,
        proposal: proposal.clone(),
    }];
    store.put_preview_layers(identity, layers, proposal)
}

#[test]
fn preview_workspace_uses_exact_detached_revision_without_switching_active_checkout() {
    let directory = tempfile::tempdir().expect("directory");
    let repository = Repository::init(directory.path()).expect("repository");
    let reviewed = commit(&repository, directory.path(), FIRST_CONTENT);
    let active = commit(&repository, directory.path(), SECOND_CONTENT);
    let authorization = PreviewStartAuthorization::reviewer_action(PreviewIdentity {
        repository_identity: "directory:1:2".to_owned(),
        provider_repository_id: "11111111111111111111111111111111".to_owned(),
        pull_request_id: "22222222222222222222222222222222".to_owned(),
        revision: reviewed.to_string(),
    })
    .expect("authorization");
    let workspace = prepare_preview_workspace(
        &authorization,
        directory.path().to_str().expect("path"),
        &proposal(),
    )
    .expect("workspace");
    assert!(!workspace.path().join(".git").exists());
    assert_eq!(repository.worktrees().expect("worktrees").len(), 0);
    assert_eq!(
        std::fs::read_to_string(workspace.path().join("web/index.html")).expect("reviewed file"),
        FIRST_CONTENT
    );
    assert_eq!(repository.head().expect("active head").target(), Some(active));
    assert_eq!(
        std::fs::read_to_string(directory.path().join("web/index.html")).expect("active file"),
        SECOND_CONTENT
    );
    workspace.remove().expect("cleanup");
}

#[test]
fn preview_snapshot_is_registered_before_revision_bytes_are_written() {
    let directory = tempfile::tempdir().expect("directory");
    let repository = Repository::init(directory.path()).expect("repository");
    let revision = commit(&repository, directory.path(), FIRST_CONTENT);
    let identity = PreviewIdentity {
        repository_identity: "directory:1:2".to_owned(),
        provider_repository_id: "11111111111111111111111111111111".to_owned(),
        pull_request_id: "22222222222222222222222222222222".to_owned(),
        revision: revision.to_string(),
    };
    let data = tempfile::tempdir().expect("app data");
    let store = Arc::new(open_app_sql_store(data.path()).expect("store"));
    let configured = proposal();
    put_proposal(&store, identity.clone(), configured.clone()).expect("proposal");
    store
        .set_preview_authorization(
            identity.clone(),
            shared_types::preview::PreviewLocalAuthorization {
                proposal_sha256: configured.digest().expect("digest"),
                secret_refs: Vec::new(),
                allowed_requirements: Vec::new(),
            },
        )
        .expect("authorize");
    let session = store.begin_preview_session(identity.clone()).expect("session");
    let authorization =
        PreviewStartAuthorization::reviewer_action(identity.clone()).expect("action");
    let snapshot = prepare_preview_workspace_recorded(
        &authorization,
        directory.path().to_str().expect("path"),
        &configured,
        |path| {
            assert!(path.is_dir());
            assert!(!path.join("web").exists());
            store.record_preview_snapshot(
                identity.clone(),
                session.generation,
                path.to_str().expect("snapshot path").to_owned(),
            )
        },
    )
    .expect("snapshot");
    let registered = store.list_preview_recovery_snapshots().expect("registered snapshots");
    assert_eq!(registered.len(), 1);
    assert_eq!(Path::new(&registered[0].path), snapshot.path());
    assert_eq!(
        std::fs::read_to_string(snapshot.path().join("web/index.html")).expect("snapshot content"),
        FIRST_CONTENT
    );
    std::mem::forget(snapshot);
    let service = PreviewService::new(Arc::clone(&store));
    assert_eq!(
        service.session(identity).expect("recovered session"),
        PreviewSessionOutcome::Session(shared_types::preview::PreviewSession {
            phase: PreviewPhase::Stopped,
            stop_reason: Some(PreviewStopReason::Restarted),
            cleanup_error: false,
            connection: shared_types::preview::PreviewConnection::Disconnected,
            ..session
        })
    );
}

#[test]
fn failed_snapshot_extraction_clears_registered_ownership() {
    let directory = tempfile::tempdir().expect("directory");
    let repository = Repository::init(directory.path()).expect("repository");
    let revision = commit(
        &repository,
        directory.path(),
        "version https://git-lfs.github.com/spec/v1\noid sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\nsize 5\n",
    );
    let identity = PreviewIdentity {
        repository_identity: "directory:1:2".to_owned(),
        provider_repository_id: "11111111111111111111111111111111".to_owned(),
        pull_request_id: "22222222222222222222222222222222".to_owned(),
        revision: revision.to_string(),
    };
    let data = tempfile::tempdir().expect("app data");
    let store = Arc::new(open_app_sql_store(data.path()).expect("store"));
    let configured = proposal();
    put_proposal(&store, identity.clone(), configured.clone()).expect("proposal");
    store
        .set_preview_authorization(
            identity.clone(),
            shared_types::preview::PreviewLocalAuthorization {
                proposal_sha256: configured.digest().expect("digest"),
                secret_refs: Vec::new(),
                allowed_requirements: Vec::new(),
            },
        )
        .expect("authorize");
    let service = PreviewService::new(Arc::clone(&store));
    let session = store.begin_preview_session(identity.clone()).expect("session");
    service.register_preparing_for_test(&session).expect("register preparation");
    let authorization =
        PreviewStartAuthorization::reviewer_action(identity.clone()).expect("action");
    let result = prepare_preview_workspace_recorded(
        &authorization,
        directory.path().to_str().expect("path"),
        &configured,
        |path| {
            store.record_preview_snapshot(
                identity.clone(),
                session.generation,
                path.to_str().expect("snapshot path").to_owned(),
            )
        },
    );
    assert!(result.is_err());
    let pending = store.list_preview_recovery_snapshots().expect("pending snapshot");
    assert_eq!(pending.len(), 1);
    assert!(!Path::new(&pending[0].path).exists());
    service.fail_preparing_for_test(&session, false).expect("settle failed preparation");
    assert_eq!(store.list_preview_recovery_snapshots().expect("settled snapshot").len(), 0);
    let failed = store.get_preview_session(identity).expect("load session").expect("session");
    assert_eq!(failed.phase, PreviewPhase::Failed);
    assert_eq!(failed.failure, Some(shared_types::preview::PreviewFailure::Workspace));
    assert!(!failed.cleanup_error);
}

#[test]
fn refused_snapshot_registration_leaves_no_extracted_directory() {
    let directory = tempfile::tempdir().expect("directory");
    let repository = Repository::init(directory.path()).expect("repository");
    let revision = commit(&repository, directory.path(), FIRST_CONTENT);
    let authorization = PreviewStartAuthorization::reviewer_action(PreviewIdentity {
        repository_identity: "directory:1:2".to_owned(),
        provider_repository_id: "11111111111111111111111111111111".to_owned(),
        pull_request_id: "22222222222222222222222222222222".to_owned(),
        revision: revision.to_string(),
    })
    .expect("authorization");
    let mut attempted_path = None;
    let refused = prepare_preview_workspace_recorded(
        &authorization,
        directory.path().to_str().expect("path"),
        &proposal(),
        |path| {
            attempted_path = Some(path.to_path_buf());
            assert!(!path.join("web").exists());
            Err(shared_errors::Error::Validation { reason: REGISTRATION_REFUSED.to_owned() })
        },
    );
    assert!(
        matches!(refused, Err(shared_errors::Error::Validation { reason }) if reason == REGISTRATION_REFUSED)
    );
    assert!(!attempted_path.expect("attempted snapshot path").exists());
}

#[test]
fn preview_workspace_rejects_missing_project_root_and_cleans_up() {
    let directory = tempfile::tempdir().expect("directory");
    let repository = Repository::init(directory.path()).expect("repository");
    let reviewed = commit(&repository, directory.path(), FIRST_CONTENT);
    let authorization = PreviewStartAuthorization::reviewer_action(PreviewIdentity {
        repository_identity: "directory:1:2".to_owned(),
        provider_repository_id: "11111111111111111111111111111111".to_owned(),
        pull_request_id: "22222222222222222222222222222222".to_owned(),
        revision: reviewed.to_string(),
    })
    .expect("authorization");
    let mut proposal = proposal();
    proposal.project_root = "missing".to_owned();
    assert!(
        prepare_preview_workspace(
            &authorization,
            directory.path().to_str().expect("path"),
            &proposal
        )
        .is_err()
    );
    assert_eq!(repository.head().expect("head").target(), Some(reviewed));
}

#[test]
fn preview_snapshot_rejects_lfs_pointer_without_fetching_host_credentials() {
    let directory = tempfile::tempdir().expect("directory");
    let repository = Repository::init(directory.path()).expect("repository");
    let revision = commit(
        &repository,
        directory.path(),
        "version https://git-lfs.github.com/spec/v1\noid sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\nsize 5\n",
    );
    let authorization = PreviewStartAuthorization::reviewer_action(PreviewIdentity {
        repository_identity: "directory:1:2".to_owned(),
        provider_repository_id: "11111111111111111111111111111111".to_owned(),
        pull_request_id: "22222222222222222222222222222222".to_owned(),
        revision: revision.to_string(),
    })
    .expect("authorization");
    assert!(
        prepare_preview_workspace(
            &authorization,
            directory.path().to_str().expect("path"),
            &proposal(),
        )
        .is_err()
    );
    assert_eq!(repository.worktrees().expect("registrations").len(), 0);
}

#[test]
fn preview_snapshot_rejects_symlink_to_host_path() {
    let directory = tempfile::tempdir().expect("directory");
    let repository = Repository::init(directory.path()).expect("repository");
    let web = directory.path().join("web");
    std::fs::create_dir_all(&web).expect("web");
    symlink("../../host-secret", web.join("index.html")).expect("symlink");
    let mut index = repository.index().expect("index");
    index.add_path(Path::new("web/index.html")).expect("stage");
    let tree = repository.find_tree(index.write_tree().expect("tree id")).expect("tree");
    let signature = Signature::now("Preview Test", "preview@gitvane.invalid").expect("signature");
    let revision = repository
        .commit(Some("HEAD"), &signature, &signature, "symlink", &tree, &[])
        .expect("commit");
    let authorization = PreviewStartAuthorization::reviewer_action(PreviewIdentity {
        repository_identity: "directory:1:2".to_owned(),
        provider_repository_id: "11111111111111111111111111111111".to_owned(),
        pull_request_id: "22222222222222222222222222222222".to_owned(),
        revision: revision.to_string(),
    })
    .expect("authorization");
    assert!(
        prepare_preview_workspace(
            &authorization,
            directory.path().to_str().expect("path"),
            &proposal(),
        )
        .is_err()
    );
    assert_eq!(repository.worktrees().expect("registrations").len(), 0);
}

#[test]
fn preview_snapshot_rejects_gitlink_submodule() {
    let directory = tempfile::tempdir().expect("directory");
    let repository = Repository::init(directory.path()).expect("repository");
    let original = commit(&repository, directory.path(), FIRST_CONTENT);
    let mut web = repository.treebuilder(None).expect("web builder");
    web.insert("dependency", original, 0o160000).expect("gitlink");
    let web_id = web.write().expect("web tree");
    let mut root = repository.treebuilder(None).expect("root builder");
    root.insert("web", web_id, 0o040000).expect("web directory");
    let tree = repository.find_tree(root.write().expect("root tree")).expect("tree");
    let parent = repository.find_commit(original).expect("parent");
    let signature = Signature::now("Preview Test", "preview@gitvane.invalid").expect("signature");
    let revision = repository
        .commit(Some("HEAD"), &signature, &signature, "gitlink", &tree, &[&parent])
        .expect("commit");
    let authorization = PreviewStartAuthorization::reviewer_action(PreviewIdentity {
        repository_identity: "directory:1:2".to_owned(),
        provider_repository_id: "11111111111111111111111111111111".to_owned(),
        pull_request_id: "22222222222222222222222222222222".to_owned(),
        revision: revision.to_string(),
    })
    .expect("authorization");
    assert!(
        prepare_preview_workspace(
            &authorization,
            directory.path().to_str().expect("path"),
            &proposal(),
        )
        .is_err()
    );
    assert_eq!(repository.worktrees().expect("registrations").len(), 0);
}

#[test]
fn stop_during_preparation_cancels_and_removes_the_snapshot() {
    let directory = tempfile::tempdir().expect("directory");
    let repository = Repository::init(directory.path()).expect("repository");
    let revision = commit(&repository, directory.path(), FIRST_CONTENT);
    let identity = PreviewIdentity {
        repository_identity: "directory:1:2".to_owned(),
        provider_repository_id: "11111111111111111111111111111111".to_owned(),
        pull_request_id: "22222222222222222222222222222222".to_owned(),
        revision: revision.to_string(),
    };
    let data = tempfile::tempdir().expect("app data");
    let store = Arc::new(open_app_sql_store(data.path()).expect("store"));
    let proposal = proposal();
    put_proposal(&store, identity.clone(), proposal.clone()).expect("proposal");
    store
        .set_preview_authorization(
            identity.clone(),
            shared_types::preview::PreviewLocalAuthorization {
                proposal_sha256: proposal.digest().expect("digest"),
                secret_refs: Vec::new(),
                allowed_requirements: Vec::new(),
            },
        )
        .expect("authorize");
    let service = PreviewService::new(Arc::clone(&store));
    let session = store.begin_preview_session(identity.clone()).expect("begin");
    service.register_preparing_for_test(&session).expect("register preparation");
    let stopped = service.stop(identity.clone(), session.generation).expect("stop");
    assert!(
        matches!(stopped, PreviewSessionOutcome::Session(ref current) if current.phase == PreviewPhase::Stopping)
    );
    let authorization =
        PreviewStartAuthorization::reviewer_action(identity.clone()).expect("action");
    let workspace = prepare_preview_workspace(
        &authorization,
        directory.path().to_str().expect("path"),
        &proposal,
    )
    .expect("workspace");
    let workspace_path = workspace.path().to_path_buf();
    service.finish_preparing_for_test(session, workspace).expect("cancelled cleanup");
    assert!(!workspace_path.exists());
    let final_session = store.get_preview_session(identity).expect("load").expect("session");
    assert_eq!(final_session.phase, PreviewPhase::Stopped);
    assert_eq!(final_session.stop_reason, Some(PreviewStopReason::Cancelled));
    assert_eq!(repository.worktrees().expect("registrations").len(), 0);
}

#[test]
fn missing_recovery_repository_is_a_typed_unavailable_session() {
    let data = tempfile::tempdir().expect("app data");
    let store = Arc::new(open_app_sql_store(data.path()).expect("store"));
    let identity = PreviewIdentity {
        repository_identity: "directory:1:2".to_owned(),
        provider_repository_id: "11111111111111111111111111111111".to_owned(),
        pull_request_id: "22222222222222222222222222222222".to_owned(),
        revision: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_owned(),
    };
    let proposal = proposal();
    put_proposal(&store, identity.clone(), proposal.clone()).expect("proposal");
    store
        .set_preview_authorization(
            identity.clone(),
            shared_types::preview::PreviewLocalAuthorization {
                proposal_sha256: proposal.digest().expect("digest"),
                secret_refs: Vec::new(),
                allowed_requirements: Vec::new(),
            },
        )
        .expect("authorize");
    let session = store.begin_preview_session(identity.clone()).expect("begin");
    store
        .record_preview_workspace(
            identity.clone(),
            session.generation,
            "/missing/gitvane/repository/.git".to_owned(),
            "check-0123456789abcdef0123456789abcdef".to_owned(),
            std::env::temp_dir()
                .join(git_engine::LOCAL_CHECK_WORKTREE_ROOT_PREFIX)
                .join("check-0123456789abcdef0123456789abcdef")
                .to_str()
                .expect("managed path")
                .to_owned(),
        )
        .expect("record");
    let service = PreviewService::new(Arc::clone(&store));
    assert_eq!(
        service.session(identity.clone()).expect("outcome"),
        PreviewSessionOutcome::Unavailable(PreviewUnavailable::Workspace)
    );
    assert_eq!(
        store.get_preview_session(identity).expect("load").expect("session").phase,
        PreviewPhase::Preparing
    );
}

#[test]
fn startup_recovers_the_registered_preview_snapshot() {
    let directory = tempfile::tempdir().expect("directory");
    let repository = Repository::init(directory.path()).expect("repository");
    let revision = commit(&repository, directory.path(), FIRST_CONTENT);
    let identity = PreviewIdentity {
        repository_identity: "directory:1:2".to_owned(),
        provider_repository_id: "11111111111111111111111111111111".to_owned(),
        pull_request_id: "22222222222222222222222222222222".to_owned(),
        revision: revision.to_string(),
    };
    let data = tempfile::tempdir().expect("app data");
    let store = Arc::new(open_app_sql_store(data.path()).expect("store"));
    let proposal = proposal();
    put_proposal(&store, identity.clone(), proposal.clone()).expect("proposal");
    store
        .set_preview_authorization(
            identity.clone(),
            shared_types::preview::PreviewLocalAuthorization {
                proposal_sha256: proposal.digest().expect("digest"),
                secret_refs: Vec::new(),
                allowed_requirements: Vec::new(),
            },
        )
        .expect("authorize");
    let session = store.begin_preview_session(identity.clone()).expect("begin");
    let authorization =
        PreviewStartAuthorization::reviewer_action(identity.clone()).expect("action");
    let workspace = prepare_preview_workspace(
        &authorization,
        directory.path().to_str().expect("path"),
        &proposal,
    )
    .expect("workspace");
    let path = workspace.path().to_path_buf();
    store
        .record_preview_snapshot(
            identity.clone(),
            session.generation,
            path.to_str().expect("path").to_owned(),
        )
        .expect("record");
    std::mem::forget(workspace);
    assert_eq!(repository.worktrees().expect("registrations").len(), 0);
    let service = PreviewService::new(Arc::clone(&store));
    assert!(!path.exists());
    assert_eq!(repository.worktrees().expect("registrations").len(), 0);
    assert!(store.list_preview_recovery_snapshots().expect("pending").is_empty());
    assert_eq!(
        service.session(identity).expect("outcome"),
        PreviewSessionOutcome::Session(shared_types::preview::PreviewSession {
            phase: PreviewPhase::Stopped,
            stop_reason: Some(PreviewStopReason::Restarted),
            cleanup_error: false,
            connection: shared_types::preview::PreviewConnection::Disconnected,
            ..session
        })
    );
}

#[test]
fn missing_snapshot_on_restart_is_cleanly_recovered() {
    let data = tempfile::tempdir().expect("app data");
    let store = Arc::new(open_app_sql_store(data.path()).expect("store"));
    let identity = PreviewIdentity {
        repository_identity: "directory:1:2".to_owned(),
        provider_repository_id: "11111111111111111111111111111111".to_owned(),
        pull_request_id: "22222222222222222222222222222222".to_owned(),
        revision: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_owned(),
    };
    let proposal = proposal();
    put_proposal(&store, identity.clone(), proposal.clone()).expect("proposal");
    store
        .set_preview_authorization(
            identity.clone(),
            shared_types::preview::PreviewLocalAuthorization {
                proposal_sha256: proposal.digest().expect("digest"),
                secret_refs: Vec::new(),
                allowed_requirements: Vec::new(),
            },
        )
        .expect("authorization");
    let session = store.begin_preview_session(identity.clone()).expect("begin");
    store
        .record_preview_snapshot(
            identity.clone(),
            session.generation,
            std::env::temp_dir()
                .canonicalize()
                .expect("temporary root")
                .join(git_engine::PREVIEW_SNAPSHOT_ROOT)
                .join(format!(
                    "revision-{}",
                    shared_types::AgentRunId::generate().expect("unique name").to_hex()
                ))
                .to_str()
                .expect("path")
                .to_owned(),
        )
        .expect("record");
    let service = PreviewService::new(Arc::clone(&store));
    assert_eq!(
        service.session(identity).expect("session"),
        PreviewSessionOutcome::Session(shared_types::preview::PreviewSession {
            phase: PreviewPhase::Stopped,
            stop_reason: Some(PreviewStopReason::Restarted),
            cleanup_error: false,
            connection: shared_types::preview::PreviewConnection::Disconnected,
            ..session
        })
    );
}

#[test]
fn failed_preview_without_cleanup_error_keeps_its_failure_state() {
    let data = tempfile::tempdir().expect("app data");
    let store = Arc::new(open_app_sql_store(data.path()).expect("store"));
    let identity = PreviewIdentity {
        repository_identity: "directory:1:2".to_owned(),
        provider_repository_id: "11111111111111111111111111111111".to_owned(),
        pull_request_id: "22222222222222222222222222222222".to_owned(),
        revision: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_owned(),
    };
    let proposal = proposal();
    put_proposal(&store, identity.clone(), proposal.clone()).expect("proposal");
    store
        .set_preview_authorization(
            identity.clone(),
            shared_types::preview::PreviewLocalAuthorization {
                proposal_sha256: proposal.digest().expect("digest"),
                secret_refs: Vec::new(),
                allowed_requirements: Vec::new(),
            },
        )
        .expect("authorize");
    let service = PreviewService::new(Arc::clone(&store));
    let session = store.begin_preview_session(identity.clone()).expect("begin");
    let failed = store
        .advance_preview_session(
            identity.clone(),
            session.generation,
            PreviewPhase::Failed,
            Some(shared_types::preview::PreviewFailure::Workspace),
            None,
            false,
        )
        .expect("fail");
    assert_eq!(service.session(identity).expect("outcome"), PreviewSessionOutcome::Session(failed));
}

#[tokio::test]
async fn another_worktree_cannot_start_with_the_first_worktrees_scoped_proposal() {
    let directory = tempfile::tempdir().expect("directory");
    let repository = Repository::init(directory.path()).expect("repository");
    let revision = commit(&repository, directory.path(), FIRST_CONTENT);
    let worktree_root = tempfile::tempdir().expect("worktree root");
    let second_path = worktree_root.path().join("second");
    repository.worktree("second", &second_path, None).expect("second worktree");
    let common = git_engine::repository_identity(directory.path().to_str().expect("path"))
        .expect("common repository");
    let repository_identity =
        shared_types::RepositoryIdentity::from_directory(&common).expect("repository identity");
    let repository_id = store::RecordId::parse(&"11".repeat(store::RECORD_ID_LENGTH / "11".len()))
        .expect("repository id");
    let account_id = store::RecordId::parse(&"22".repeat(store::RECORD_ID_LENGTH / "22".len()))
        .expect("account id");
    let provider_id = store::RecordId::parse(&"33".repeat(store::RECORD_ID_LENGTH / "33".len()))
        .expect("provider id");
    let pull_id = store::RecordId::parse(&"44".repeat(store::RECORD_ID_LENGTH / "44".len()))
        .expect("pull request id");
    let local = store::RepositoryRecord {
        id: repository_id,
        canonical_git_dir: store::LocalDirectoryPath::parse(common.to_str().expect("common path"))
            .expect("local path"),
        display_name: "preview fixture".to_owned(),
        last_opened_at: 1,
        pinned_rank: None,
    };
    let account = store::ProviderAccountRecord {
        id: account_id.clone(),
        provider_kind: store::StoredProviderKind::GitHub,
        deployment: store::StoredDeployment::Cloud,
        host: store::ProviderHost::parse("github.com").expect("host"),
        origin: "https://github.com:443".to_owned(),
        remote_account_id: "fixture-account".to_owned(),
        credential_reference: store::CredentialReference::parse("keychain:github.com/ngg")
            .expect("credential reference"),
        login: Some("fixture".to_owned()),
    };
    let provider = store::ProviderRepositoryRecord {
        id: provider_id.clone(),
        provider_account_id: account_id,
        remote_repository_id: "fixture-repository".to_owned(),
        display_name: "fixture/repository".to_owned(),
        full_path: "fixture/repository".to_owned(),
    };
    let pull_request = store::PullRequestRecord {
        id: pull_id.clone(),
        provider_repository_id: provider_id.clone(),
        remote_pull_request_id: "fixture-pr".to_owned(),
        number: 1,
        title: "preview fixture".to_owned(),
        state: store::PullRequestState::Open,
        head_oid: store::CommitOid::parse(&revision.to_string()).expect("head oid"),
        fetched_at: 1,
        base_oid: None,
        author: None,
        labels: None,
        review_decision: None,
        provider_updated_at: None,
        facts: Default::default(),
    };
    let data = tempfile::tempdir().expect("app data");
    let mut connection =
        store::open_migrated(&store::sql_database_path(data.path())).expect("database");
    store::upsert_repository(&mut connection, &local).expect("repository row");
    store::upsert_provider_account(&mut connection, &account).expect("account row");
    store::upsert_provider_repository(&mut connection, &provider).expect("provider row");
    store::upsert_pull_request(&mut connection, &pull_request).expect("pull request row");
    store::persist_repository_provider_link(&mut connection, &local, &provider, 1).expect("link");
    drop(connection);
    let identity = PreviewIdentity {
        repository_identity: repository_identity.as_str().to_owned(),
        provider_repository_id: provider_id.as_str().to_owned(),
        pull_request_id: pull_id.as_str().to_owned(),
        revision: revision.to_string(),
    };
    let store = Arc::new(open_app_sql_store(data.path()).expect("store"));
    let service = PreviewService::new(Arc::clone(&store));
    let first_context = shared_types::repository_configuration::ResolutionContext {
        branch_name: repository.head().expect("head").shorthand().map(str::to_owned),
        worktree_identity: Some(
            shared_types::RepositoryIdentity::from_directory(directory.path())
                .expect("first worktree identity")
                .as_str()
                .to_owned(),
        ),
    };
    let proposal = proposal();
    service
        .save_proposals(
            identity.clone(),
            vec![PreviewProposalLayer {
                scope: ConfigurationScope::Worktree {
                    worktree_identity: first_context
                        .worktree_identity
                        .clone()
                        .expect("first identity"),
                },
                proposal: proposal.clone(),
            }],
            first_context,
        )
        .expect("scoped proposal");
    service
        .authorize(
            identity.clone(),
            shared_types::preview::PreviewLocalAuthorization {
                proposal_sha256: proposal.digest().expect("digest"),
                secret_refs: Vec::new(),
                allowed_requirements: Vec::new(),
            },
        )
        .expect("authorization");
    let outcome = service
        .start(shared_types::preview::StartPreviewRequest {
            repository_path: second_path.to_str().expect("second path").to_owned(),
            identity,
        })
        .await
        .expect("start outcome");
    assert_eq!(
        outcome,
        shared_types::preview::PreviewStartOutcome::Unavailable(PreviewUnavailable::Configuration)
    );
    assert_eq!(repository.worktrees().expect("registered worktrees").len(), 1);
}
