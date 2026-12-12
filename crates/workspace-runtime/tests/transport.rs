use git_engine::{CredentialRequest, CredentialSource, GitCredential};
#[path = "common/guarded_transport_execution.rs"]
mod guarded_transport_execution;
use guarded_transport_execution::execute_transport;
use shared_errors::Error;
use shared_types::{FetchRequest, JobId, PullPolicy, PullRequest, PullStatus, PushRequest};
use std::sync::{
    Arc, Condvar, Mutex,
    atomic::{AtomicUsize, Ordering},
};
use std::time::Duration;
use workspace_runtime::jobs::{
    GitOperationKind, GitScheduler, INTERACTIVE_ADMISSION_RESERVE, MUTATION_CAPACITY,
};
use workspace_runtime::reads::{ReadOperation, ReadServices, execute_read};
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};
use workspace_runtime::transport::{
    TransportAuthority, TransportOperation, TransportResult, execute_admitted_guarded_transport,
};

const CONFIRMED_OID_HEX_BYTES: usize = 40;
const OVERSIZED_OID_HEX_BYTES: usize = CONFIRMED_OID_HEX_BYTES + 1;
const OVERSIZED_REFSPEC_COUNT: usize = 10_000;
const QUEUED_TRANSPORT_DEADLINE: Duration = Duration::from_secs(5);
const HELD_JOB_COUNT: usize = 1;
const QUEUED_SUBMISSION_COUNT: usize = 2;
const BACKGROUND_FETCH_COUNT: usize = MUTATION_CAPACITY;
const INTERACTIVE_MUTATION_DEADLINE: Duration = Duration::from_millis(500);

#[tokio::test]
async fn interactive_mutation_does_not_wait_for_running_fetches() {
    use agents::{LeaseService, SystemLeaseClock};
    use workspace_runtime::lease_gate::LeaseMutationAdmission;

    let root = tempfile::tempdir().unwrap();
    let remote = git2::Repository::init_bare(root.path().join("remote.git")).unwrap();
    bare_commit(&remote, None, "initial\n");
    remote.set_head("refs/heads/main").unwrap();
    let scope = Arc::new(RepositoryScope::default());
    let scheduler = GitScheduler::new(workspace_runtime::jobs::SchedulerLimits {
        admitted: BACKGROUND_FETCH_COUNT + INTERACTIVE_ADMISSION_RESERVE,
        ..Default::default()
    })
    .unwrap();
    let leases =
        Arc::new(LeaseService::new(BACKGROUND_FETCH_COUNT, Arc::new(SystemLeaseClock)).unwrap());
    let gate: Arc<dyn workspace_runtime::mutations::MutationAdmission> =
        Arc::new(LeaseMutationAdmission::new(Arc::clone(&scope), leases));
    let credentials: Arc<dyn CredentialSource> = Arc::new(Credentials::default());
    let running = Arc::new(AtomicUsize::new(0));
    let release = Arc::new((Mutex::new(false), Condvar::new()));
    let mut fetches = Vec::new();
    for number in 0..BACKGROUND_FETCH_COUNT {
        let path = root.path().join(format!("local-{number}"));
        git2::Repository::clone(remote.path().to_str().unwrap(), &path).unwrap();
        scope
            .grant_repository_identity(
                repository_identity_from_directory(&path).unwrap(),
                &path,
                GrantSource::UserDialog,
            )
            .unwrap();
        let admission = Arc::new(scope.admit(&path).unwrap());
        let scope = Arc::clone(&scope);
        let scheduler = scheduler.clone();
        let gate = Arc::clone(&gate);
        let credentials = Arc::clone(&credentials);
        let running = Arc::clone(&running);
        let release = Arc::clone(&release);
        fetches.push(tokio::spawn(async move {
            execute_admitted_guarded_transport(
                TransportAuthority::new(
                    scope,
                    admission,
                    credentials,
                    crate::memory_key_vault::memory_vault(),
                    workspace_runtime::app_data::app_data_dir().unwrap(),
                ),
                &scheduler,
                TransportOperation::Fetch {
                    request: FetchRequest {
                        remote_name: "origin".to_owned(),
                        refspecs: vec!["+refs/heads/main:refs/remotes/origin/main".to_owned()],
                        prune: false,
                        download_tags: false,
                    },
                },
                None,
                gate,
                git_engine::GitEnvironmentPolicy::ScrubInherited,
                move |_| {
                    running.fetch_add(1, Ordering::SeqCst);
                    let (lock, changed) = &*release;
                    let mut released = lock.lock().unwrap();
                    while !*released {
                        released = changed.wait(released).unwrap();
                    }
                    Ok(())
                },
            )
            .await
        }));
    }
    let started = tokio::time::timeout(QUEUED_TRANSPORT_DEADLINE, async {
        while running.load(Ordering::SeqCst) < BACKGROUND_FETCH_COUNT
            || scheduler.submitted_job_count() < BACKGROUND_FETCH_COUNT
        {
            tokio::task::yield_now().await;
        }
    })
    .await;
    if started.is_err() {
        let (lock, changed) = &*release;
        *lock.lock().unwrap() = true;
        changed.notify_all();
    }
    assert_eq!(running.load(Ordering::SeqCst), BACKGROUND_FETCH_COUNT);
    started.unwrap();
    let interactive = tokio::time::timeout(
        INTERACTIVE_MUTATION_DEADLINE,
        scheduler.run(
            GitOperationKind::Mutation,
            None,
            Some(workspace_runtime::jobs::named_job("interactive-behind-fetch").unwrap()),
            |_| Ok(()),
        ),
    )
    .await;
    {
        let (lock, changed) = &*release;
        *lock.lock().unwrap() = true;
        changed.notify_all();
    }
    for fetch in fetches {
        assert!(matches!(fetch.await.unwrap(), Ok(TransportResult::Fetch(_))));
    }
    assert_eq!(scheduler.submitted_job_count(), BACKGROUND_FETCH_COUNT + 1);
    assert!(interactive.is_ok(), "interactive mutation queued behind fetch");
    interactive.unwrap().unwrap();
}

async fn submit_repeated_fetch(
    scope: Arc<RepositoryScope>,
    scheduler: GitScheduler,
    admission: Arc<workspace_runtime::repository_scope::RepositoryAdmission>,
    gate: Arc<dyn workspace_runtime::mutations::MutationAdmission>,
    credentials: Arc<dyn CredentialSource>,
) -> Result<TransportResult, Error> {
    execute_admitted_guarded_transport(
        TransportAuthority::new(
            scope,
            admission,
            credentials,
            crate::memory_key_vault::memory_vault(),
            workspace_runtime::app_data::app_data_dir().unwrap(),
        ),
        &scheduler,
        TransportOperation::Fetch {
            request: FetchRequest {
                remote_name: "origin".to_owned(),
                refspecs: vec!["+refs/heads/main:refs/remotes/origin/main".to_owned()],
                prune: false,
                download_tags: false,
            },
        },
        None,
        gate,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        |_| Ok(()),
    )
    .await
}

#[tokio::test]
async fn separate_transport_mutations_both_complete_after_queueing() {
    use agents::{LeaseService, SystemLeaseClock};
    use workspace_runtime::lease_gate::LeaseMutationAdmission;

    let root = tempfile::tempdir().unwrap();
    let remote = git2::Repository::init_bare(root.path().join("remote.git")).unwrap();
    bare_commit(&remote, None, "initial\n");
    remote.set_head("refs/heads/main").unwrap();
    let path = root.path().join("local");
    git2::Repository::clone(remote.path().to_str().unwrap(), &path).unwrap();
    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(
            repository_identity_from_directory(&path).unwrap(),
            &path,
            GrantSource::UserDialog,
        )
        .unwrap();
    let admission = Arc::new(scope.admit(&path).unwrap());
    let common = admission.common().to_path_buf();
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let leases =
        Arc::new(LeaseService::new(QUEUED_SUBMISSION_COUNT, Arc::new(SystemLeaseClock)).unwrap());
    let gate: Arc<dyn workspace_runtime::mutations::MutationAdmission> =
        Arc::new(LeaseMutationAdmission::new(Arc::clone(&scope), leases));
    let credentials: Arc<dyn CredentialSource> = Arc::new(Credentials::default());
    let (entered, started) = tokio::sync::oneshot::channel();
    let (release, waiting) = std::sync::mpsc::channel();
    let held_scheduler = scheduler.clone();
    let held = tokio::spawn(async move {
        held_scheduler
            .run(
                GitOperationKind::Mutation,
                Some(common),
                Some(workspace_runtime::jobs::named_job("transport-mutation-holder").unwrap()),
                move |_| {
                    entered.send(()).unwrap();
                    waiting.recv_timeout(QUEUED_TRANSPORT_DEADLINE).unwrap();
                    Ok(())
                },
            )
            .await
    });
    tokio::time::timeout(QUEUED_TRANSPORT_DEADLINE, started).await.unwrap().unwrap();
    let first = tokio::spawn(submit_repeated_fetch(
        Arc::clone(&scope),
        scheduler.clone(),
        Arc::clone(&admission),
        Arc::clone(&gate),
        Arc::clone(&credentials),
    ));
    tokio::time::timeout(QUEUED_TRANSPORT_DEADLINE, async {
        while scheduler.submitted_job_count() < HELD_JOB_COUNT + 1 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let second =
        tokio::spawn(submit_repeated_fetch(scope, scheduler.clone(), admission, gate, credentials));
    tokio::time::timeout(QUEUED_TRANSPORT_DEADLINE, async {
        while scheduler.submitted_job_count() < HELD_JOB_COUNT + QUEUED_SUBMISSION_COUNT {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    release.send(()).unwrap();
    held.await.unwrap().unwrap();
    assert!(matches!(first.await.unwrap(), Ok(TransportResult::Fetch(_))));
    assert!(matches!(second.await.unwrap(), Ok(TransportResult::Fetch(_))));
    assert_eq!(scheduler.submitted_job_count(), HELD_JOB_COUNT + QUEUED_SUBMISSION_COUNT);
}

#[tokio::test]
async fn local_transport_rejects_oversized_fetch_refspec_vectors_before_dispatch() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("local");
    git2::Repository::init(&path).unwrap();
    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(
            repository_identity_from_directory(&path).unwrap(),
            &path,
            GrantSource::UserDialog,
        )
        .unwrap();
    let operation = TransportOperation::Fetch {
        request: FetchRequest {
            remote_name: "origin".into(),
            refspecs: vec![
                "refs/heads/main:refs/remotes/origin/main".into();
                OVERSIZED_REFSPEC_COUNT
            ],
            prune: false,
            download_tags: false,
        },
    };
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let result = execute_transport(
        scope,
        &scheduler,
        path,
        operation,
        Arc::new(Credentials::default()),
        None,
    )
    .await;
    assert!(matches!(result, Err(Error::Validation { .. })));
}

#[test]
fn gui_pull_conflict_policy_survives_transport_wire_round_trip() {
    let operation = TransportOperation::PullAbortingConflicts {
        request: PullRequest { policy: PullPolicy::Rebase },
    };
    let encoded = serde_json::to_string(&operation).unwrap();
    let decoded: TransportOperation = serde_json::from_str(&encoded).unwrap();
    assert!(matches!(
        decoded,
        TransportOperation::PullAbortingConflicts {
            request: PullRequest { policy: PullPolicy::Rebase }
        }
    ));
}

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
    let blob = repo.blob(body.as_bytes()).unwrap();
    let mut builder = repo.treebuilder(None).unwrap();
    builder.insert("file.txt", blob, 0o100644).unwrap();
    let id = builder.write().unwrap();
    let tree = repo.find_tree(id).unwrap();
    let signature = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
    let parent = parent.map(|id| repo.find_commit(id).unwrap());
    let parents: Vec<_> = parent.iter().collect();
    repo.commit(Some("refs/heads/main"), &signature, &signature, body, &tree, &parents).unwrap()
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
        TransportOperation::Pull { request: PullRequest { policy: PullPolicy::FastForwardOnly } },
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
            force: false,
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
