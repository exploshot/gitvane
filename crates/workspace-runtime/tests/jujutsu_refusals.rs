#![cfg(unix)]
use agents::{LeaseService, SystemLeaseClock};
use shared_errors::Error;
use shared_types::dependency_actions::{DependencyBumpPlan, LockRewriteBlocker};
use shared_types::dependency_insights::{DependencyIdentity, Ecosystem, PackageSource};
use shared_types::{
    DeleteRemoteBranchRequest, FetchRequest, MissingContents, PullPolicy, PullRequest,
    PushRefspecRequest, PushRequest, SubmoduleAddRequest, SubtreeAddRequest, SubtreePullRequest,
    SubtreePushRequest, SwitchChangesChoice, SwitchWithChangesRequest, WorkingFileSaveRequest,
    WorkingFileVersion, WorktreeLockRequest,
};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use workspace_runtime::jobs::{GitScheduler, MutationInterruption};
use workspace_runtime::lease_gate::LeaseMutationAdmission;
use workspace_runtime::mutations::{MutationAdmission, MutationOperation};
use workspace_runtime::repository_leases::RepositoryLocalLeaseBackend;
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};
use workspace_runtime::stack_mutation::execute_guarded_stack_mutation;
use workspace_runtime::team_document_sync::TeamDocumentSyncRequest;
use workspace_runtime::transport::{
    TransportOperation, TransportRequest, execute_guarded_transport,
};

const JUJUTSU_STORE: &str = ".jj/repo";
const TRACKING_REFSPEC: &str = "+refs/heads/main:refs/remotes/origin/main";
const LOCAL_REFSPEC: &str = "refs/heads/main:refs/heads/other";

fn text(value: &str) -> String {
    value.to_owned()
}

fn refused_mutations() -> Vec<MutationOperation> {
    vec![
        MutationOperation::FillLfsPointers {},
        MutationOperation::SkipNativeRebase {},
        MutationOperation::ContinueRevert {},
        MutationOperation::AbortRevert {},
        MutationOperation::ContinueCherryPick {},
        MutationOperation::AbortCherryPick {},
        MutationOperation::SkipCherryPick {},
        MutationOperation::ForgetSequence {},
        MutationOperation::StageFile { path: text("a") },
        MutationOperation::UnstageFile { path: text("a") },
        MutationOperation::UnstagePaths { paths: vec![text("a")] },
        MutationOperation::IntentToAddPaths { paths: vec![text("a")] },
        MutationOperation::StagePathspec { paths: vec![text("a")], force: false },
        MutationOperation::DeleteTag { name: text("v1") },
        MutationOperation::ClearIndexMarks { paths: vec![text("a")] },
        MutationOperation::RemoveRemote { name: text("origin") },
        MutationOperation::InitSubmodule { submodule_path: text("sub") },
        MutationOperation::RestoreDiscard { id: text("id") },
        MutationOperation::DeleteDiscard { id: text("id") },
        MutationOperation::WorktreeLock {
            request: WorktreeLockRequest { worktree_path: text("a"), locked: false, reason: None },
        },
    ]
}

fn allowed_mutations() -> Vec<MutationOperation> {
    vec![
        MutationOperation::SaveWorkingFile {
            request: WorkingFileSaveRequest {
                path: text("a"),
                content: text("b"),
                version: WorkingFileVersion {
                    scope: text("scope"),
                    identity: text("identity"),
                    blob_oid: "a".repeat(40),
                    mode: 0o100644,
                },
            },
        },
        MutationOperation::IgnoreFile { file: text("a") },
        MutationOperation::IgnorePaths { paths: vec![text("a")] },
        MutationOperation::WriteProjectConfig { files: Vec::new() },
        MutationOperation::WriteDependencyBump {
            plan: DependencyBumpPlan {
                identity: DependencyIdentity {
                    ecosystem: Ecosystem::CratesIo,
                    name: text("serde"),
                    alias_of: None,
                    source: PackageSource::Registry,
                    version: None,
                    manifest_path: text("Cargo.toml"),
                    workspace_root: text("."),
                },
                from: text("1"),
                to: text("2"),
                files: Vec::new(),
                lockfile: LockRewriteBlocker::LockfileAbsent,
            },
        },
    ]
}

fn fetch(refspec: &str) -> FetchRequest {
    FetchRequest {
        remote_name: text("origin"),
        refspecs: vec![text(refspec)],
        prune: false,
        download_tags: false,
    }
}

fn pull() -> PullRequest {
    PullRequest { target: None, expected_branch: None, policy: PullPolicy::FastForwardOnly }
}

fn refused_transports() -> Vec<TransportOperation> {
    let changes = SwitchWithChangesRequest {
        target: text("main"),
        choice: SwitchChangesChoice::Carry,
        include_untracked: false,
        expected_head_oid: None,
        expected_branch: None,
    };
    vec![
        TransportOperation::Fetch { request: fetch(LOCAL_REFSPEC) },
        TransportOperation::Unshallow { request: fetch(LOCAL_REFSPEC) },
        TransportOperation::Pull { request: pull() },
        TransportOperation::PullWithChanges { request: pull(), changes },
        TransportOperation::PullAbortingConflicts { request: pull() },
        TransportOperation::UpdateSubmodule { submodule_path: text("sub") },
        TransportOperation::AddSubmodule {
            request: SubmoduleAddRequest {
                url: text("../other"),
                path: text("sub"),
                branch: None,
                resolved_url: None,
            },
        },
        TransportOperation::PushSubtree {
            request: SubtreePushRequest {
                prefix: text("sub"),
                remote_url: text("../other"),
                git_ref: text("main"),
                lfs_allowed: Vec::new(),
                configured_remote: None,
            },
        },
        TransportOperation::AddSubtree {
            request: SubtreeAddRequest {
                prefix: text("sub"),
                remote_url: text("../other"),
                git_ref: text("main"),
                squash: true,
                address_confirmed: false,
                configured_remote: None,
            },
        },
        TransportOperation::PullSubtree {
            request: SubtreePullRequest {
                prefix: text("sub"),
                remote_url: text("../other"),
                git_ref: text("main"),
                squash: true,
                address_confirmed: false,
                configured_remote: None,
            },
        },
    ]
}

fn allowed_transports() -> Vec<TransportOperation> {
    vec![
        TransportOperation::Fetch { request: fetch(TRACKING_REFSPEC) },
        TransportOperation::Unshallow { request: fetch(TRACKING_REFSPEC) },
        TransportOperation::FetchMissing {
            contents: MissingContents::Commit { revision: text("HEAD") },
        },
        TransportOperation::Push {
            request: PushRequest {
                remote_name: text("origin"),
                branch_name: text("main"),
                lfs_allowed: Vec::new(),
            },
        },
        TransportOperation::PushRefspec {
            request: PushRefspecRequest {
                expected_address_digest: None,
                skip_lfs_push: false,
                expected_local_oid: None,
                remote_name: text("origin"),
                source_branch: text("main"),
                destination_branch: text("main"),
                expected_remote_oid: None,
                no_verify: false,
                lfs_allowed: Vec::new(),
            },
        },
        TransportOperation::DeleteRemoteBranch {
            request: DeleteRemoteBranchRequest {
                remote_name: text("origin"),
                branch_name: text("other"),
                expected_remote_oid: None,
            },
        },
        TransportOperation::RemoteTip { remote_name: text("origin"), branch_name: text("main") },
        TransportOperation::RemoteRefs { remote_name: text("origin"), pattern: None },
        TransportOperation::TeamDocumentSync {
            request: TeamDocumentSyncRequest {
                remote_name: text("origin"),
                document: text("document"),
                take_ownership: false,
            },
        },
    ]
}

fn repository(root: &Path) -> PathBuf {
    let repo = git2::Repository::init(root.join("repo")).unwrap();
    let signature = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
    let tree = repo.find_tree(repo.index().unwrap().write_tree().unwrap()).unwrap();
    repo.commit(Some("HEAD"), &signature, &signature, "initial", &tree, &[]).unwrap();
    root.join("repo").canonicalize().unwrap()
}

fn gate(path: &Path) -> (Arc<RepositoryScope>, Arc<LeaseMutationAdmission>) {
    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(
            repository_identity_from_directory(path).unwrap(),
            path,
            GrantSource::UserDialog,
        )
        .unwrap();
    let leases = Arc::new(LeaseService::new(2, Arc::new(SystemLeaseClock)).unwrap());
    (scope.clone(), Arc::new(LeaseMutationAdmission::new(scope, leases)))
}

#[test]
fn a_jujutsu_write_holds_the_whole_repository_and_a_git_write_its_worktree() {
    for jujutsu in [true, false] {
        let root = tempfile::tempdir().unwrap();
        let path = repository(root.path());
        if jujutsu {
            std::fs::create_dir_all(path.join(JUJUTSU_STORE)).unwrap();
        }
        let (scope, gate) = gate(&path);
        let admission = Arc::new(scope.admit(&path).unwrap());
        let whole = RepositoryLocalLeaseBackend::new(scope, admission.clone()).unwrap();
        let edit = MutationOperation::EditCommit { revision: text("@") };
        let held = gate.acquire_for_operation(admission, &edit).unwrap();
        assert_eq!(whole.live_record().unwrap().is_some(), jujutsu);
        held.release().unwrap();
        assert!(whole.live_record().unwrap().is_none());
    }
}

#[tokio::test]
async fn a_colocated_repository_refuses_each_listed_write_and_admits_the_rest() {
    workspace_runtime::jujutsu::keep_indexes_in(PathBuf::from(env!("CARGO_TARGET_TMPDIR")));
    let root = tempfile::tempdir().unwrap();
    let path = repository(root.path());
    std::fs::create_dir_all(path.join(JUJUTSU_STORE)).unwrap();
    let (scope, gate) = gate(&path);
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let admit = || Arc::new(scope.admit(&path).unwrap());

    let refused = refused_mutations();
    assert!(refused.len() >= 20);
    for operation in refused {
        let outcome = gate.acquire_for_operation(admit(), &operation).map(drop);
        assert!(matches!(outcome, Err(Error::JujutsuRepository)), "{operation:?}");
    }
    let allowed = allowed_mutations();
    assert!(!allowed.is_empty());
    for operation in allowed {
        gate.acquire_for_operation(admit(), &operation).unwrap().release().unwrap();
    }

    let allowed = allowed_transports();
    assert!(!allowed.is_empty());
    for operation in allowed {
        assert!(operation.keeps_jujutsu_state().unwrap(), "{operation:?}");
    }
    let refused = refused_transports();
    assert!(!refused.is_empty());
    for operation in refused {
        let label = format!("{operation:?}");
        let outcome = execute_guarded_transport(
            scope.clone(),
            &scheduler,
            Arc::new(engine_git::MissingCredentialSource),
            crate::memory_key_vault::memory_vault(),
            gate.clone(),
            TransportRequest {
                path: path.clone(),
                operation,
                job: None,
                environment: engine_git::GitEnvironmentPolicy::ScrubInherited,
                data_dir: root.path().join("data"),
            },
        )
        .await;
        assert!(matches!(outcome, Err(Error::JujutsuRepository)), "{label}");
    }

    let outcome = execute_guarded_stack_mutation(
        &scheduler,
        scope.clone(),
        admit(),
        gate.clone(),
        MutationInterruption::Unsupported,
        None,
        |_, _| Ok(()),
    )
    .await;
    assert!(matches!(outcome, Err(Error::JujutsuRepository)));
}
