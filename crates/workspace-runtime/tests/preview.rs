#[path = "../../store/tests/support/preview_workspace_seed.rs"]
mod preview_workspace_seed;

#[path = "../../store/tests/support/preview_seed.rs"]
mod preview_seed;

use crate::record_seed::SeedStore;
use workspace_runtime::preview_setup::{
    PreviewSetupChange, PreviewSetupChoices, PreviewValueStore,
};

use agents::microvm::backend::GuestLayerDisk;
use agents::microvm::preview_services::PreviewServicesLaunch;
use git2::{Repository, Signature};
use shared_errors::{Error, PreviewSourceUnavailableReason};
use shared_types::preview::{
    GuestLiveness, MAX_PREVIEW_ADAPTER_INSTANCES, MAX_PREVIEW_ADAPTER_MESSAGE_BYTES,
    PREVIEW_OID_BYTES, PREVIEW_SCHEMA_VERSION, PreviewAdapterStatus, PreviewApproval,
    PreviewCapabilities, PreviewCommand, PreviewConfigurationEdit, PreviewConfigurationOutcome,
    PreviewIdentity, PreviewPhase, PreviewProposal, PreviewProposalLayer, PreviewReadiness,
    PreviewRejection, PreviewSession, PreviewSessionOutcome, PreviewStartAuthorization,
    PreviewStartOutcome, PreviewStopReason, PreviewUnavailable, StartPreviewRequest,
};
use shared_types::preview_services::{
    PREVIEW_SERVICES_VM_DISK_BYTES, PREVIEW_SERVICES_VM_MEMORY_BYTES, PreviewPlanFrontend,
    preview_services_vm_memory_bytes,
};
use shared_types::repository_configuration::ConfigurationScope;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use store::open_app_sql_store;
use workspace_runtime::agent_run_microvm::LayerBuildStopped;
use workspace_runtime::preview::{
    PreviewClock, PreviewGuest, PreviewGuestLauncher, PreviewGuestLimits, PreviewGuestStop,
    PreviewLaunchRequest, PreviewPairStart, PreviewService, prepare_preview_workspace_recorded,
};
use workspace_runtime::preview_adapter::{existing_source_paths, read_report};
use workspace_runtime::preview_configuration::preview_configuration;
use workspace_runtime::preview_guest_layers::{GuestLayerProvision, PreviewGuestLayers};
use workspace_runtime::preview_images::PreviewImagePlan;
use workspace_runtime::preview_service_start::{
    PreviewServiceSources, PreviewServiceStarter, PreviewServicesPreparation,
};
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};

const ADAPTER_PREFIX: &str = "web/";
const ADAPTER_REVISION: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

#[test]
fn a_page_can_only_name_changed_files_in_a_small_well_formed_report() {
    let changed = ["web/src/App.vue", "web/src/Card.vue", "server/main.rs"].map(str::to_owned);
    let read =
        |report: &serde_json::Value| read_report(&report.to_string(), ADAPTER_PREFIX, &changed);
    let report = |instances: serde_json::Value| serde_json::json!({"state": "mapped", "adapter": "vue", "instances": instances});
    let snapshot = read(&report(serde_json::json!([
        {"id": 1, "path": "src/App.vue"},
        {"id": 2, "path": "src/App.vue"},
        {"id": 3, "path": "src/Unchanged.vue"},
        {"id": 4, "path": "../server/main.rs"},
        {"id": 5, "path": "/etc/hosts"},
    ])))
    .expect("a well-formed report");
    assert_eq!(snapshot.status, PreviewAdapterStatus::Available);
    let named: Vec<_> = snapshot
        .instances
        .iter()
        .map(|instance| (instance.instance_id.as_str(), instance.source.path.as_str()))
        .collect();
    assert_eq!(named, [("1", "src/App.vue"), ("2", "src/App.vue")]);

    let crowd: Vec<_> = (0..=MAX_PREVIEW_ADAPTER_INSTANCES)
        .map(|id| serde_json::json!({"id": id, "path": "src/App.vue"}))
        .collect();
    let long = "a".repeat(MAX_PREVIEW_ADAPTER_MESSAGE_BYTES);
    for forged in [
        report(serde_json::json!(crowd)),
        report(serde_json::json!([{"id": 1, "path": long}])),
        report(serde_json::json!([{"id": "1'));open('/", "path": "src/App.vue"}])),
        report(serde_json::json!([{"id": 1, "path": "src/App.vue", "open": true}])),
        serde_json::json!({"state": "mapped", "adapter": "shell", "instances": []}),
        serde_json::json!({"state": "waiting", "adapter": null, "instances": [
            {"id": 1, "path": "src/App.vue"}
        ]}),
        serde_json::json!({"state": "failed", "adapter": null, "instances": []}),
    ] {
        assert!(matches!(read(&forged), Err(Error::Validation { .. })), "{forged}");
    }
}

#[test]
fn preview_sources_stay_inside_the_checkout_and_must_exist() {
    let directory = tempfile::tempdir().expect("directory");
    let root = directory.path().join("checkout");
    std::fs::create_dir(&root).expect("checkout");
    std::fs::write(root.join("App.vue"), "app").expect("source");
    std::fs::write(directory.path().join("secret.vue"), "secret").expect("outside file");
    std::os::unix::fs::symlink("../secret.vue", root.join("Link.vue")).expect("link");
    let read = |path: &str| existing_source_paths(&root, &[path.to_owned()]);

    assert_eq!(read("App.vue").expect("a source in the checkout"), ["App.vue"]);
    for outside in ["../secret.vue", "Link.vue"] {
        assert!(matches!(read(outside), Err(Error::Validation { .. })), "{outside}");
    }
    assert!(matches!(
        read("Missing.vue"),
        Err(Error::PreviewSourceUnavailable {
            reason: PreviewSourceUnavailableReason::NotFound,
            ..
        })
    ));
}

const IMAGE: &str = "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const BASE_CONTENT: &str = "base";
const FIRST_CONTENT: &str = "first revision\n";
const SECOND_CONTENT: &str = "active revision\n";
const REGISTRATION_REFUSED: &str = "registration refused";
const MONITOR_TEST_DEADLINE: Duration = Duration::from_secs(3);
const MONITOR_TEST_POLL: Duration = Duration::from_millis(20);
const VM_SESSION_ID: &str = "0123456789abcdef0123456789abcdef";
const DEAD_PROCESS_IDENTITY: &str = "{\"pid\":4294967295,\"start_time\":1,\"boot_id\":\"absent\"}";
const PREVIEW_TEST_ENDPOINT: &str = "http://127.0.0.1:3000";
const HTTP_PROBE_OK: u16 = 200;

#[tokio::test]
async fn preview_start_rechecks_the_repository_grant() {
    let data = tempfile::tempdir().expect("preview data");
    let repository_path = data.path().join("repository");
    Repository::init(&repository_path).expect("repository");
    let identity = repository_identity_from_directory(&repository_path).expect("identity");
    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(identity.clone(), &repository_path, GrantSource::UserDialog)
        .expect("grant");
    let store = Arc::new(open_app_sql_store(data.path()).expect("store"));
    let service = PreviewService::new(store).with_repository_scope(Arc::clone(&scope));
    assert!(scope.remove_repository_grant(identity.as_str()).expect("revoke"));
    let request = StartPreviewRequest {
        repository_path: repository_path.to_str().expect("path").to_owned(),
        identity: PreviewIdentity {
            repository_identity: identity.as_str().to_owned(),
            provider_repository_id: "11111111111111111111111111111111".to_owned(),
            pull_request_id: "22222222222222222222222222222222".to_owned(),
            revision: "a".repeat(PREVIEW_OID_BYTES),
        },
    };
    let error = service.start(request).await.expect_err("revoked repository grant");
    assert!(matches!(error, Error::RepositoryNotInSession { .. }));
}

#[tokio::test]
async fn preview_start_reports_a_vanished_granted_repository() {
    let data = tempfile::tempdir().expect("preview data");
    let repository_path = data.path().join("repository");
    Repository::init(&repository_path).expect("repository");
    let identity = repository_identity_from_directory(&repository_path).expect("identity");
    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(identity.clone(), &repository_path, GrantSource::UserDialog)
        .expect("grant");
    let store = Arc::new(open_app_sql_store(data.path()).expect("store"));
    let service = PreviewService::new(store).with_repository_scope(scope);
    let request = StartPreviewRequest {
        repository_path: repository_path.to_str().expect("path").to_owned(),
        identity: PreviewIdentity {
            repository_identity: identity.as_str().to_owned(),
            provider_repository_id: "11111111111111111111111111111111".to_owned(),
            pull_request_id: "22222222222222222222222222222222".to_owned(),
            revision: "a".repeat(PREVIEW_OID_BYTES),
        },
    };
    std::fs::remove_dir_all(&repository_path).expect("remove repository");
    let error = service.start(request).await.expect_err("missing repository error");
    assert!(
        matches!(&error, Error::RepositoryPathUnavailable { path } if path == &repository_path)
    );
    assert!(error.to_string().contains(repository_path.to_str().expect("repository path")));
}

#[tokio::test]
async fn preview_identity_reports_a_removed_repository() {
    let data = tempfile::tempdir().expect("data");
    let repository = data.path().join("repository");
    std::fs::create_dir(&repository).expect("repository directory");
    let store = Arc::new(open_app_sql_store(data.path()).expect("store"));
    let service = PreviewService::peer(store);
    std::fs::remove_dir(&repository).expect("remove repository");
    let error = service
        .resolve_identity(&repository, VM_SESSION_ID, ADAPTER_REVISION)
        .await
        .expect_err("repository read error");
    assert!(
        matches!(&error, Error::RepositoryNotFound { path } if path == &repository),
        "{error:?}"
    );
}

#[test]
fn local_approval_is_bound_to_the_current_proposal_digest() {
    let data = tempfile::tempdir().expect("app data");
    let store = Arc::new(open_app_sql_store(data.path()).expect("store"));
    let service = PreviewService::new(Arc::clone(&store));
    let identity = PreviewIdentity {
        repository_identity: "directory:1:2".to_owned(),
        provider_repository_id: "11111111111111111111111111111111".to_owned(),
        pull_request_id: "22222222222222222222222222222222".to_owned(),
        revision: "a".repeat(PREVIEW_OID_BYTES),
    };
    let first = proposal();
    put_proposal(&store, identity.clone(), first.clone()).expect("first proposal");
    assert!(
        service
            .settings(identity.clone())
            .expect("settings")
            .expect("proposal")
            .local_authorization
            .is_none()
    );
    service
        .approve(identity.clone(), first.digest().expect("digest"), PreviewApproval::Configuration)
        .expect("approve");
    let approved = service.settings(identity.clone()).expect("settings").expect("proposal");
    assert_eq!(
        approved.local_authorization.expect("authorization").proposal_sha256,
        first.digest().expect("digest")
    );
    let mut changed = first;
    changed.start.args.push("dev".to_owned());
    put_proposal(&store, identity.clone(), changed).expect("changed proposal");
    assert!(
        service
            .settings(identity)
            .expect("settings")
            .expect("proposal")
            .local_authorization
            .is_none()
    );
}

#[test]
fn approval_refuses_a_proposal_saved_after_the_reviewer_read_it() {
    let data = tempfile::tempdir().expect("app data");
    let store = Arc::new(open_app_sql_store(data.path()).expect("store"));
    let service = PreviewService::new(Arc::clone(&store));
    let identity = PreviewIdentity {
        repository_identity: "directory:1:2".to_owned(),
        provider_repository_id: "11111111111111111111111111111111".to_owned(),
        pull_request_id: "22222222222222222222222222222222".to_owned(),
        revision: "a".repeat(PREVIEW_OID_BYTES),
    };
    let first = proposal();
    put_proposal(&store, identity.clone(), first).expect("first proposal");
    let reviewed_digest =
        service.settings(identity.clone()).expect("settings").expect("proposal").proposal_sha256;
    let mut second = proposal();
    second.start.args.push("changed".to_owned());
    put_proposal(&store, identity.clone(), second.clone()).expect("second proposal");

    let rejected =
        service.approve(identity.clone(), reviewed_digest, PreviewApproval::Configuration);
    assert!(matches!(rejected, Err(shared_errors::Error::PreviewProposalStale)));
    let stored = service.settings(identity).expect("settings").expect("proposal");
    assert_eq!(stored.proposal, second);
    assert!(stored.local_authorization.is_none());
}

const SINGLE_PREVIEW_SESSION: usize = 1;

fn commit(repository: &Repository, root: &Path, content: &str) -> git2::Oid {
    git_fixtures::write_file(root, "web/index.html", content);
    git_fixtures::stage(repository, "web/index.html");
    if root.join("web/src/Card.vue").is_file() {
        git_fixtures::stage(repository, "web/src/Card.vue");
    }
    let signature = git_fixtures::signature("Preview Test", "preview@gitvane.invalid");
    let parent = repository.head().ok().and_then(|head| head.peel_to_commit().ok());
    let parents: Vec<_> = parent.iter().map(|parent| parent.id()).collect();
    git_fixtures::commit_staged_to(repository, Some("HEAD"), &parents, "revision", &signature)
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
        egress_hosts: Vec::new(),
        backend: None,
        recipe: None,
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
    let expected =
        store.get_preview_settings(identity.clone())?.map(|settings| settings.proposal_sha256);
    store.put_preview_layers(identity, layers, proposal, expected).map(drop)
}

fn begin_authorized_session(store: &store::SqlStore, identity: PreviewIdentity) -> PreviewSession {
    let proposal = proposal();
    put_proposal(store, identity.clone(), proposal.clone()).expect("proposal");
    store
        .set_preview_authorization(
            identity.clone(),
            shared_types::preview::PreviewLocalAuthorization {
                proposal_sha256: proposal.digest().expect("digest"),
                secret_refs: Vec::new(),
                allowed_requirements: Vec::new(),
                allowed_hosts: Vec::new(),
            },
        )
        .expect("authorize");
    preview_seed::current_pull_request(store, &identity);
    store
        .begin_preview_session_for_pull_request_with_owner(identity, None)
        .expect("begin")
        .expect("current pull request")
}

#[test]
fn host_preview_capacity_counts_preparing_and_installing_sessions() {
    let data = tempfile::tempdir().expect("app data");
    let store = open_app_sql_store(data.path()).expect("store");
    let identity = PreviewIdentity {
        repository_identity: "directory:1:2".to_owned(),
        provider_repository_id: "11111111111111111111111111111111".to_owned(),
        pull_request_id: "22222222222222222222222222222222".to_owned(),
        revision: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_owned(),
    };
    let session = begin_authorized_session(&store, identity.clone());
    assert_eq!(
        workspace_runtime::preview::active_preview_session_count(&store).expect("count"),
        SINGLE_PREVIEW_SESSION
    );
    store
        .advance_preview_session(
            identity,
            session.generation,
            PreviewPhase::Installing,
            None,
            None,
            false,
        )
        .expect("installing");
    assert_eq!(
        workspace_runtime::preview::active_preview_session_count(&store).expect("count"),
        SINGLE_PREVIEW_SESSION
    );
}

#[test]
fn peer_preview_reads_do_not_recover_or_stop_an_owned_session() {
    let data = tempfile::tempdir().expect("app data");
    let store = Arc::new(open_app_sql_store(data.path()).expect("store"));
    let identity = PreviewIdentity {
        repository_identity: "directory:1:2".to_owned(),
        provider_repository_id: "11111111111111111111111111111111".to_owned(),
        pull_request_id: "22222222222222222222222222222222".to_owned(),
        revision: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_owned(),
    };
    let session = begin_authorized_session(&store, identity.clone());
    let peer = PreviewService::peer(Arc::clone(&store));
    assert_eq!(
        peer.session(identity.clone()).expect("peer status"),
        PreviewSessionOutcome::Unavailable(PreviewUnavailable::GuestRuntime)
    );
    assert_eq!(
        peer.stop(identity.clone(), session.generation).expect("peer stop"),
        PreviewSessionOutcome::Unavailable(PreviewUnavailable::GuestRuntime)
    );
    let persisted = store.get_preview_session(identity).expect("stored session").expect("session");
    assert_eq!(persisted.phase, PreviewPhase::Preparing);
    assert_eq!(persisted.generation, session.generation);
}

struct UnusedValues;

impl PreviewValueStore for UnusedValues {
    fn read(&self, _repository_identity: &str) -> shared_errors::Result<Option<Vec<u8>>> {
        unreachable!()
    }

    fn write(&self, _repository_identity: &str, _values: &[u8]) -> shared_errors::Result<()> {
        unreachable!()
    }

    fn remove(&self, _repository_identity: &str) -> shared_errors::Result<()> {
        unreachable!()
    }
}

#[tokio::test]
async fn preview_open_without_resources_preserves_authorization_and_foreign_owner_refusal() {
    let (fixture, generation) =
        running_fixture(Arc::new(FakeLauncher::new()), Arc::new(FakeClock::new())).await;
    let service = PreviewService::from_resources(
        Arc::clone(&fixture.store),
        fixture._data.path(),
        None,
        Arc::new(InstalledGuestLayers),
        Arc::new(|_, _| unreachable!()),
        Arc::new(UnusedValues),
    );
    let common = git_engine::repository_metadata(&fixture.request.repository_path)
        .unwrap()
        .common()
        .to_path_buf();
    let expected_preconditions = service.preflight().await.unwrap();
    assert!(expected_preconditions.contains(&PreviewUnavailable::Sidecars));
    let opened = service
        .open_review(
            Path::new(&common),
            &fixture.request.repository_path,
            &fixture.identity.pull_request_id,
            &fixture.identity.revision,
        )
        .await
        .unwrap();
    let workspace_runtime::preview::PreviewReview::Opened(opened) = opened else {
        panic!("preflight hid the running preview");
    };
    assert!(opened.settings.unwrap().local_authorization.is_some());
    assert_eq!(
        opened.session,
        PreviewSessionOutcome::Unavailable(PreviewUnavailable::GuestRuntime)
    );
    assert_eq!(opened.preconditions, expected_preconditions);
    fixture.service.stop(fixture.identity, generation).unwrap();
}

#[test]
fn preview_workspace_uses_exact_detached_revision_without_switching_active_checkout() {
    let (directory, repository) = git_fixtures::repository();
    let reviewed = commit(&repository, directory.path(), FIRST_CONTENT);
    let active = commit(&repository, directory.path(), SECOND_CONTENT);
    let authorization = PreviewStartAuthorization::reviewer_action(PreviewIdentity {
        repository_identity: "directory:1:2".to_owned(),
        provider_repository_id: "11111111111111111111111111111111".to_owned(),
        pull_request_id: "22222222222222222222222222222222".to_owned(),
        revision: reviewed.to_string(),
    })
    .expect("authorization");
    let workspace = prepare_preview_workspace_recorded(
        &authorization,
        directory.path().to_str().expect("path"),
        &proposal(),
        |_| Ok(()),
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
fn preview_snapshot_rejects_lfs_pointer_without_fetching_host_credentials() {
    let (directory, repository) = git_fixtures::repository();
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
        prepare_preview_workspace_recorded(
            &authorization,
            directory.path().to_str().expect("path"),
            &proposal(),
            |_| Ok(()),
        )
        .is_err()
    );
    assert_eq!(repository.worktrees().expect("registrations").len(), 0);
}

#[test]
fn preview_snapshot_rejects_symlink_to_host_path() {
    let (directory, repository) = git_fixtures::repository();
    let web = directory.path().join("web");
    std::fs::create_dir_all(&web).expect("web");
    std::os::unix::fs::symlink("../../host-secret", web.join("index.html")).expect("symlink");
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
        prepare_preview_workspace_recorded(
            &authorization,
            directory.path().to_str().expect("path"),
            &proposal(),
            |_| Ok(()),
        )
        .is_err()
    );
    assert_eq!(repository.worktrees().expect("registrations").len(), 0);
}

#[test]
fn missing_recovery_repository_preserves_the_error() {
    let data = tempfile::tempdir().expect("app data");
    let store = Arc::new(open_app_sql_store(data.path()).expect("store"));
    let broken_identity = PreviewIdentity {
        repository_identity: "directory:1:2".to_owned(),
        provider_repository_id: "11111111111111111111111111111111".to_owned(),
        pull_request_id: "22222222222222222222222222222222".to_owned(),
        revision: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_owned(),
    };
    let healthy_identity = PreviewIdentity {
        repository_identity: "directory:3:4".to_owned(),
        provider_repository_id: "11111111111111111111111111111111".to_owned(),
        pull_request_id: "33333333333333333333333333333333".to_owned(),
        revision: "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".to_owned(),
    };
    begin_authorized_session(&store, broken_identity.clone());
    preview_workspace_seed::workspace(
        &store,
        &broken_identity,
        "/missing/gitvane/repository/.git",
        "check-0123456789abcdef0123456789abcdef",
        std::env::temp_dir()
            .join(git_engine::LOCAL_CHECK_WORKTREE_ROOT_PREFIX)
            .join("check-0123456789abcdef0123456789abcdef")
            .to_str()
            .expect("managed path"),
    );
    begin_authorized_session(&store, healthy_identity.clone());
    let service = PreviewService::new(Arc::clone(&store));
    assert_eq!(
        service.session(broken_identity.clone()).expect("broken outcome"),
        PreviewSessionOutcome::Unavailable(PreviewUnavailable::Workspace)
    );
    let broken_logs =
        store.get_preview_session(broken_identity).expect("load").expect("session").logs;
    let broken_logs = String::from_utf8_lossy(&broken_logs);
    assert!(broken_logs.contains("/missing/gitvane/repository/.git"), "{broken_logs}");
    assert!(service.session(healthy_identity.clone()).is_ok());
    assert_eq!(
        store.get_preview_session(healthy_identity).expect("load").expect("session").phase,
        PreviewPhase::Stopped
    );
}

#[test]
fn startup_recovers_the_registered_preview_snapshot() {
    let (directory, repository) = git_fixtures::repository();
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
                allowed_hosts: Vec::new(),
            },
        )
        .expect("authorize");
    preview_seed::current_pull_request(&store, &identity);
    let session = store
        .begin_preview_session_for_pull_request_with_owner(identity.clone(), None)
        .expect("begin")
        .expect("current pull request");
    let authorization =
        PreviewStartAuthorization::reviewer_action(identity.clone()).expect("action");
    let workspace = prepare_preview_workspace_recorded(
        &authorization,
        directory.path().to_str().expect("path"),
        &proposal,
        |_| Ok(()),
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
            guest_running: Some(false),
            snapshot_residue: Some(false),
            ..session
        })
    );
}

struct FakeGuestState {
    stopped: usize,
    refuse_stop: bool,
    guest_running_on_refusal: bool,
    exited: bool,
}

struct FakeGuest {
    state: Mutex<FakeGuestState>,
}

impl FakeGuest {
    fn new() -> Self {
        Self {
            state: Mutex::new(FakeGuestState {
                stopped: 0,
                refuse_stop: false,
                guest_running_on_refusal: true,
                exited: false,
            }),
        }
    }
}

impl PreviewGuest for FakeGuest {
    fn endpoint(&self) -> Option<String> {
        Some(PREVIEW_TEST_ENDPOINT.to_owned())
    }

    fn bootstrap_url(&self) -> shared_errors::Result<Option<String>> {
        Ok(None)
    }

    fn probe_route(&self, _route: &str) -> shared_errors::Result<u16> {
        Ok(HTTP_PROBE_OK)
    }

    fn stop(&self) -> PreviewGuestStop {
        let mut state = self.state.lock().expect("guest state");
        state.stopped += 1;
        if state.refuse_stop {
            PreviewGuestStop::Residue { guest_running: state.guest_running_on_refusal }
        } else {
            PreviewGuestStop::Stopped
        }
    }

    fn wait(&self) -> shared_errors::Result<Option<()>> {
        Ok(self.state.lock().expect("guest state").exited.then_some(()))
    }

    fn logs(&self) -> shared_errors::Result<Vec<Vec<u8>>> {
        Ok(Vec::new())
    }
}

struct RealProcessGuest {
    child: Mutex<std::process::Child>,
}

impl RealProcessGuest {
    fn new() -> Self {
        let child = std::process::Command::new("sh")
            .arg("-c")
            .arg("exit 1")
            .spawn()
            .expect("spawn guest process");
        Self { child: Mutex::new(child) }
    }
}

impl PreviewGuest for RealProcessGuest {
    fn endpoint(&self) -> Option<String> {
        Some(PREVIEW_TEST_ENDPOINT.to_owned())
    }

    fn bootstrap_url(&self) -> shared_errors::Result<Option<String>> {
        Ok(None)
    }

    fn probe_route(&self, _route: &str) -> shared_errors::Result<u16> {
        Ok(HTTP_PROBE_OK)
    }

    fn stop(&self) -> PreviewGuestStop {
        PreviewGuestStop::Stopped
    }

    fn wait(&self) -> shared_errors::Result<Option<()>> {
        let mut child =
            self.child.lock().map_err(|_| Error::Ipc { detail: "guest lock".to_owned() })?;
        match child.wait() {
            Ok(status) if status.success() => Ok(Some(())),
            Ok(_) => Err(Error::MicroVmFailed {
                stage: shared_errors::MicroVmStage::Stream,
                session_id: shared_errors::MicroVmSessionId::try_from(VM_SESSION_ID.to_owned())
                    .map_err(|_| Error::Ipc { detail: "session id".to_owned() })?,
                cause: None,
            }),
            Err(error) => Err(Error::Ipc { detail: error.to_string() }),
        }
    }

    fn logs(&self) -> shared_errors::Result<Vec<Vec<u8>>> {
        Ok(Vec::new())
    }
}

struct LaunchGate {
    entered: AtomicBool,
    released: Mutex<bool>,
    signal: Condvar,
}

impl LaunchGate {
    fn new() -> Self {
        Self {
            entered: AtomicBool::new(false),
            released: Mutex::new(false),
            signal: Condvar::new(),
        }
    }

    fn release(&self) {
        *self.released.lock().expect("gate") = true;
        self.signal.notify_all();
    }
}

struct PreviewLaunchRecord {
    snapshot_path: PathBuf,
    image: String,
    toolchain: String,
    install: PreviewCommand,
    start: PreviewCommand,
    readiness: PreviewReadiness,
    limits: PreviewGuestLimits,
    services: Option<(Vec<String>, String)>,
    frontend: Option<PreviewPlanFrontend>,
}

struct FakeLauncher {
    guest: Arc<FakeGuest>,
    override_guest: Option<Arc<dyn PreviewGuest>>,
    launches: Mutex<Vec<PreviewLaunchRecord>>,
    teardown_after_record: AtomicBool,
    refuse_recovery: AtomicBool,
    recovered_with_snapshot: Mutex<Vec<bool>>,
    record_ownership: AtomicBool,
    gate: Option<Arc<LaunchGate>>,
    install_fails: bool,
    failing_service: Option<&'static str>,
    memory_bytes: u64,
}

impl FakeLauncher {
    fn new() -> Self {
        Self {
            guest: Arc::new(FakeGuest::new()),
            override_guest: None,
            launches: Mutex::new(Vec::new()),
            teardown_after_record: AtomicBool::new(false),
            refuse_recovery: AtomicBool::new(false),
            recovered_with_snapshot: Mutex::new(Vec::new()),
            record_ownership: AtomicBool::new(false),
            gate: None,
            install_fails: false,
            failing_service: None,
            memory_bytes: u64::MAX,
        }
    }

    fn with_guest(guest: Arc<dyn PreviewGuest>) -> Self {
        Self { override_guest: Some(guest), ..Self::new() }
    }
}

impl PreviewGuestLauncher for FakeLauncher {
    fn memory_bytes(&self) -> shared_errors::Result<Option<u64>> {
        Ok(Some(self.memory_bytes))
    }

    fn managed_image(&self, _toolchain: &str) -> shared_errors::Result<Option<String>> {
        Ok(None)
    }

    fn launch(
        &self,
        request: PreviewLaunchRequest<'_>,
        record: &dyn Fn(agents::microvm::preview::PreviewVmOwnership) -> shared_errors::Result<()>,
    ) -> shared_errors::Result<Arc<dyn PreviewGuest>> {
        let PreviewLaunchRequest {
            snapshot_path,
            image,
            toolchain,
            install,
            start,
            readiness,
            limits,
            services,
            frontend,
            output,
            ..
        } = request;
        if let Some(service) = self.failing_service {
            output(format!("[{service}] refused to start\n").into_bytes());
            return Err(shared_errors::Error::PreviewServiceFailed { service: service.to_owned() });
        }
        if self.install_fails {
            output(b"npm ERR! missing".to_vec());
            return Err(shared_errors::Error::MicroVmRefused {
                stage: shared_errors::MicroVmStage::Stream,
                reason: shared_errors::MicroVmRefusal::PreviewInstallFailed,
            });
        }
        if self.record_ownership.load(Ordering::SeqCst) {
            let root = snapshot_path.parent().expect("snapshot root");
            let ownership = agents::microvm::preview::PreviewVmOwnership {
                session_id: shared_errors::MicroVmSessionId::try_from(VM_SESSION_ID.to_owned())
                    .expect("session id"),
                share_path: root.join(format!("gitvane-preview-{VM_SESSION_ID}")),
                scratch_path: root.join(VM_SESSION_ID).join("scratch.raw"),
                liveness: GuestLiveness::Unknown,
                launched: false,
            };
            record(ownership.clone())?;
            if self.teardown_after_record.load(Ordering::SeqCst) {
                std::fs::create_dir(&ownership.share_path).expect("VM share");
                record(agents::microvm::preview::PreviewVmOwnership {
                    liveness: GuestLiveness::ProcessIdentity(DEAD_PROCESS_IDENTITY.to_owned()),
                    launched: true,
                    ..ownership.clone()
                })?;
            }
        }
        self.launches.lock().expect("launches").push(PreviewLaunchRecord {
            snapshot_path: snapshot_path.to_path_buf(),
            image: image.to_owned(),
            toolchain: toolchain.to_owned(),
            install: install.clone(),
            start: start.clone(),
            readiness: readiness.clone(),
            limits,
            services: services.map(|held| (held.names.clone(), held.directory.clone())),
            frontend: frontend.cloned(),
        });
        if let Some(gate) = &self.gate {
            gate.entered.store(true, Ordering::SeqCst);
            let mut released = gate.released.lock().expect("gate");
            while !*released {
                released = gate.signal.wait(released).expect("wait");
            }
        }
        if self.teardown_after_record.load(Ordering::SeqCst) {
            return Err(shared_errors::Error::MicroVmTeardown {
                session_id: shared_errors::MicroVmSessionId::try_from(VM_SESSION_ID.to_owned())
                    .expect("session id"),
                residue: vec![shared_errors::TeardownResidue {
                    kind: shared_errors::microvm::ResidueKind::VmProcess,
                    identifier: VM_SESSION_ID.to_owned(),
                }],
            });
        }
        match &self.override_guest {
            Some(guest) => Ok(Arc::clone(guest)),
            None => Ok(Arc::clone(&self.guest) as Arc<dyn PreviewGuest>),
        }
    }

    fn recover(
        &self,
        ownership: &agents::microvm::preview::PreviewVmOwnership,
    ) -> shared_errors::Result<()> {
        if !self.teardown_after_record.load(Ordering::SeqCst) {
            if ownership.share_path.exists() || ownership.scratch_path.exists() {
                return agents::microvm::preview::recover_preview_vm(ownership);
            }
            assert!(!ownership.share_path.exists());
            assert!(!ownership.scratch_path.exists());
            return Ok(());
        }
        self.recovered_with_snapshot
            .lock()
            .expect("recovery calls")
            .push(ownership.share_path.parent().expect("snapshot").exists());
        if self.refuse_recovery.load(Ordering::SeqCst) {
            return Err(shared_errors::Error::Validation {
                reason: REGISTRATION_REFUSED.to_owned(),
            });
        }
        if ownership.share_path.exists() {
            std::fs::remove_dir_all(&ownership.share_path).expect("remove VM share");
        }
        Ok(())
    }
}

struct FakeClock {
    time: Mutex<Instant>,
}

impl FakeClock {
    fn new() -> Self {
        Self { time: Mutex::new(Instant::now()) }
    }
}

impl PreviewClock for FakeClock {
    fn now(&self) -> Instant {
        *self.time.lock().expect("clock")
    }
}

struct InstalledGuestLayers;

impl PreviewGuestLayers for InstalledGuestLayers {
    fn ensure<'a>(&'a self, _layers: &'a [&'static str]) -> GuestLayerProvision<'a> {
        Box::pin(async { Ok(()) })
    }
}

struct LaunchFixture {
    base: String,
    _repository: tempfile::TempDir,
    _data: tempfile::TempDir,
    service: Arc<PreviewService>,
    store: Arc<store::SqlStore>,
    identity: PreviewIdentity,
    request: shared_types::preview::StartPreviewRequest,
}

fn run_blocking<F>(future: F) -> F::Output
where
    F: std::future::Future + Send,
    F::Output: Send,
{
    std::thread::scope(|scope| {
        scope
            .spawn(|| {
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .expect("seed runtime")
                    .block_on(future)
            })
            .join()
            .expect("seed thread")
    })
}

fn seed_preview_rows(
    store: &store::SqlStore,
    local: store::RepositoryRecord,
    account: store::ProviderAccountRecord,
    provider: store::ProviderRepositoryRecord,
    pull_request: store::PullRequestRecord,
) {
    run_blocking(async {
        store.seed_repository(local.clone()).await.expect("repository row");
        store.upsert_provider_account(account).await.expect("account row");
        store.seed_provider_repository(provider.clone()).await.expect("provider row");
        store.upsert_pull_request(pull_request).await.expect("pull request row");
        store.persist_repository_provider_link(local, provider, 1).await.expect("link");
    });
}

fn launch_fixture(launcher: Arc<FakeLauncher>, clock: Arc<FakeClock>) -> LaunchFixture {
    launch_fixture_with_configuration(launcher, clock, true)
}

fn launch_fixture_with_configuration(
    launcher: Arc<FakeLauncher>,
    clock: Arc<FakeClock>,
    configure: bool,
) -> LaunchFixture {
    launch_fixture_from(launcher, clock, configure, &[])
}

fn launch_fixture_from(
    launcher: Arc<FakeLauncher>,
    clock: Arc<FakeClock>,
    configure: bool,
    files: &[(&str, &str)],
) -> LaunchFixture {
    let configured = proposal();
    let (directory, repository) = git_fixtures::repository();
    for (path, content) in files {
        git_fixtures::write_file(directory.path(), path, content);
        git_fixtures::stage(&repository, path);
    }
    std::fs::create_dir_all(directory.path().join("web/src")).expect("Vue source directory");
    std::fs::write(directory.path().join("web/src/Card.vue"), "component").expect("Vue source");
    let base = commit(&repository, directory.path(), BASE_CONTENT).to_string();
    let revision = commit(&repository, directory.path(), FIRST_CONTENT);
    let common = git_engine::repository_identity(directory.path().to_str().expect("path"))
        .expect("common repository");
    let repository_identity =
        shared_types::RepositoryIdentity::from_directory(&common).expect("repository identity");
    let repository_id =
        store::RecordId::parse(&"11".repeat(store::RECORD_ID_LENGTH / 2)).expect("repository id");
    let account_id =
        store::RecordId::parse(&"22".repeat(store::RECORD_ID_LENGTH / 2)).expect("account id");
    let provider_id =
        store::RecordId::parse(&"33".repeat(store::RECORD_ID_LENGTH / 2)).expect("provider id");
    let pull_id =
        store::RecordId::parse(&"44".repeat(store::RECORD_ID_LENGTH / 2)).expect("pull request id");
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
        base_oid: Some(store::CommitOid::parse(&base).expect("base oid")),
        author: None,
        labels: None,
        review_decision: None,
        provider_updated_at: None,
        facts: Default::default(),
        display: Default::default(),
    };
    let data = tempfile::tempdir().expect("app data");
    let store = Arc::new(open_app_sql_store(data.path()).expect("store"));
    seed_preview_rows(&store, local, account, provider, pull_request);
    let identity = PreviewIdentity {
        repository_identity: repository_identity.as_str().to_owned(),
        provider_repository_id: provider_id.as_str().to_owned(),
        pull_request_id: pull_id.as_str().to_owned(),
        revision: revision.to_string(),
    };
    let service = Arc::new(PreviewService::with_launcher_and_clock(
        Arc::clone(&store),
        launcher.clone(),
        clock,
        Arc::new(InstalledGuestLayers),
    ));
    if configure {
        service
            .save_proposals(
                identity.clone(),
                vec![PreviewProposalLayer {
                    scope: ConfigurationScope::Repository,
                    proposal: configured.clone(),
                }],
                shared_types::repository_configuration::ResolutionContext {
                    branch_name: Some(
                        repository.head().expect("head").shorthand().expect("branch").to_owned(),
                    ),
                    worktree_identity: Some(
                        shared_types::RepositoryIdentity::from_directory(directory.path())
                            .expect("worktree identity")
                            .as_str()
                            .to_owned(),
                    ),
                },
                None,
            )
            .expect("proposal");
        service
            .authorize(
                identity.clone(),
                shared_types::preview::PreviewLocalAuthorization {
                    proposal_sha256: configured.digest().expect("digest"),
                    secret_refs: Vec::new(),
                    allowed_requirements: Vec::new(),
                    allowed_hosts: Vec::new(),
                },
            )
            .expect("authorization");
    }
    let request = shared_types::preview::StartPreviewRequest {
        repository_path: directory.path().to_str().expect("path").to_owned(),
        identity: identity.clone(),
    };
    LaunchFixture { _repository: directory, _data: data, service, store, identity, request, base }
}

async fn running_fixture(
    launcher: Arc<FakeLauncher>,
    clock: Arc<FakeClock>,
) -> (LaunchFixture, u64) {
    let fixture = launch_fixture(launcher, clock);
    let outcome = fixture.service.start(fixture.request.clone()).await.expect("start");
    let shared_types::preview::PreviewStartOutcome::Session(session) = outcome else {
        panic!("expected running session");
    };
    assert_eq!(session.phase, PreviewPhase::Running);
    assert_eq!(session.endpoint.as_deref(), Some("http://127.0.0.1:3000"));
    (fixture, session.generation)
}

#[tokio::test]
async fn preview_launch_receives_authorized_image_toolchain_commands_and_limits() {
    let launcher = Arc::new(FakeLauncher::new());
    let (fixture, generation) =
        running_fixture(Arc::clone(&launcher), Arc::new(FakeClock::new())).await;
    {
        let launches = launcher.launches.lock().expect("launches");
        assert_eq!(launches.len(), 1);
        assert_eq!(launches[0].image, IMAGE);
        assert_eq!(launches[0].toolchain, proposal().toolchain);
        assert_eq!(launches[0].install, proposal().install);
        assert_eq!(launches[0].start, proposal().start);
        assert_eq!(launches[0].readiness, proposal().readiness);
        assert_eq!(launches[0].limits, PreviewGuestLimits::default());
    }
    fixture.service.stop(fixture.identity, generation).expect("stop");
}

#[tokio::test]
async fn a_failed_install_is_named_and_keeps_its_log() {
    let mut fake = FakeLauncher::new();
    fake.install_fails = true;
    let fixture = launch_fixture(Arc::new(fake), Arc::new(FakeClock::new()));
    fixture.service.start(fixture.request.clone()).await.expect_err("the install fails");
    let PreviewSessionOutcome::Session(session) =
        fixture.service.session(fixture.identity).expect("session")
    else {
        panic!("session unavailable");
    };
    assert_eq!(session.failure, Some(shared_types::preview::PreviewFailure::Install));
    assert_eq!(session.logs, b"npm ERR! missing");
}

#[tokio::test]
async fn a_refused_second_side_leaves_no_half_started_pair() {
    let launcher = Arc::new(FakeLauncher::new());
    let fixture = launch_fixture(Arc::clone(&launcher), Arc::new(FakeClock::new()));
    let unsynced =
        PreviewIdentity { revision: "a".repeat(PREVIEW_OID_BYTES), ..fixture.identity.clone() };
    let pair = [fixture.identity.clone(), unsynced];
    let path = fixture.request.repository_path.as_str();

    let refused = fixture.service.start_pair(path, pair.clone(), 1).await.expect("capacity");
    assert!(matches!(refused, PreviewPairStart::Refused(PreviewUnavailable::Capacity)));
    assert!(launcher.launches.lock().expect("launches").is_empty());

    let refused = fixture.service.start_pair(path, pair, 2).await.expect("pair");
    assert!(matches!(refused, PreviewPairStart::Refused(PreviewUnavailable::Revision)));
    assert_eq!(launcher.launches.lock().expect("launches").len(), 1);
    assert_eq!(launcher.guest.state.lock().expect("guest").stopped, 1);
    let PreviewSessionOutcome::Session(first) =
        fixture.service.session(fixture.identity.clone()).expect("session")
    else {
        panic!("the first side has no session");
    };
    assert_eq!(first.phase, PreviewPhase::Stopped);
}

#[tokio::test]
async fn preview_starts_only_after_hosts_outside_the_registries_are_approved() {
    let launcher = Arc::new(FakeLauncher::new());
    let fixture = launch_fixture(Arc::clone(&launcher), Arc::new(FakeClock::new()));
    let mut configured = proposal();
    configured.egress_hosts = vec!["*.example.com".to_owned(), "registry.npmjs.org".to_owned()];
    let layers = vec![PreviewProposalLayer {
        scope: ConfigurationScope::Repository,
        proposal: configured.clone(),
    }];
    let prior = proposal().digest().expect("prior digest");
    fixture
        .service
        .save_proposals(fixture.identity.clone(), layers, Default::default(), Some(prior))
        .expect("proposal");
    let digest = configured.digest().expect("digest");
    let approve =
        |approval| fixture.service.approve(fixture.identity.clone(), digest.clone(), approval);
    approve(PreviewApproval::Hosts).expect_err("hosts before the configuration");
    approve(PreviewApproval::Configuration).expect("approve configuration");
    assert_eq!(
        fixture.service.start(fixture.request.clone()).await.expect("start"),
        PreviewStartOutcome::Unavailable(PreviewUnavailable::Authorization)
    );
    assert!(launcher.launches.lock().expect("launches").is_empty());
    approve(PreviewApproval::Hosts).expect("approve hosts");
    let settings =
        fixture.service.settings(fixture.identity.clone()).expect("settings").expect("proposal");
    assert_eq!(settings.local_authorization.expect("approved").allowed_hosts, ["*.example.com"]);
    let outcome = fixture.service.start(fixture.request.clone()).await.expect("start");
    let PreviewStartOutcome::Session(session) = outcome else {
        panic!("expected running session");
    };
    fixture.service.stop(fixture.identity, session.generation).expect("stop");
}

#[tokio::test]
async fn explicit_preview_stop_stops_guest_before_snapshot_removal() {
    let launcher = Arc::new(FakeLauncher::new());
    let (fixture, generation) =
        running_fixture(Arc::clone(&launcher), Arc::new(FakeClock::new())).await;
    let snapshot = launcher.launches.lock().expect("launches")[0]
        .snapshot_path
        .parent()
        .expect("snapshot")
        .to_path_buf();
    assert!(snapshot.exists());
    let PreviewSessionOutcome::Session(stopped) =
        fixture.service.stop(fixture.identity, generation).expect("stop")
    else {
        panic!("stop unavailable");
    };
    assert_eq!(stopped.phase, PreviewPhase::Stopped);
    assert_eq!(stopped.guest_running, Some(false));
    assert_eq!(stopped.endpoint, None);
    assert_eq!(stopped.snapshot_residue, Some(false));
    assert_eq!(launcher.guest.state.lock().expect("guest").stopped, 1);
    assert!(!snapshot.exists());
}

#[tokio::test]
async fn stopping_every_preview_ends_the_running_guest_once() {
    let launcher = Arc::new(FakeLauncher::new());
    let (fixture, _) = running_fixture(Arc::clone(&launcher), Arc::new(FakeClock::new())).await;
    fixture.service.stop_all().await.expect("stop all");
    let PreviewSessionOutcome::Session(stopped) =
        fixture.service.session(fixture.identity.clone()).expect("session")
    else {
        panic!("session unavailable");
    };
    assert_eq!(stopped.phase, PreviewPhase::Stopped);
    fixture.service.stop_all().await.expect("nothing left to stop");
    assert_eq!(launcher.guest.state.lock().expect("guest").stopped, 1);
}

#[tokio::test]
async fn an_edit_changes_only_its_layer_of_the_checked_out_file_and_needs_approval() {
    let fixture = launch_fixture(Arc::new(FakeLauncher::new()), Arc::new(FakeClock::new()));
    let path = fixture.request.repository_path.as_str();
    let file = Path::new(path).join(".gitvane/preview.yaml");
    let layer = |scope: &str| {
        format!(
            "  - scope:\n{scope}    proposal:\n      schema_version: 1\n      project_root: .\n      image: {}\n      toolchain: node\n      install:\n        executable: npm\n        args: [ci]\n      start:\n        executable: npm\n        args: [start]\n      readiness:\n        port: 5173\n        route: /health\n      capabilities:\n        browser: true\n        screenshots: true\n        interaction: true\n      requirements:\n        - name: SEED\n          seed_data: true\n",
            proposal().image
        )
    };
    std::fs::create_dir_all(file.parent().expect("directory")).expect("directory");
    let branch = "      kind: branch_pattern\n      pattern: release/*\n";
    let text = format!(
        "# our ports\nschema_version: 1\nlayers:\n{}{}",
        layer("      kind: repository\n"),
        layer(branch)
    );
    std::fs::write(&file, &text).expect("configuration");
    assert_eq!(fixture.service.configuration_has_comments(path).await.expect("read"), Ok(true));
    let edit = PreviewConfigurationEdit {
        backend: None,
        start: Some(PreviewCommand::parse_line(r#"npm run "dev server" -- --host"#).expect("line")),
        port: Some(4000),
        environment: Some(vec!["SEED".to_owned(), "API_URL".to_owned()]),
        ..PreviewConfigurationEdit::default()
    };
    let refused = PreviewConfigurationEdit {
        backend: None,
        environment: Some(vec!["not a name".to_owned()]),
        ..edit.clone()
    };
    let identity = fixture.identity.clone();
    let outcome = fixture.service.edit_configuration(path, identity.clone(), refused).await;
    assert_eq!(
        outcome.expect("refused edit"),
        PreviewConfigurationOutcome::Rejected(PreviewRejection::InvalidRequirement)
    );
    assert_eq!(std::fs::read_to_string(&file).expect("unchanged file"), text);

    let outcome = fixture.service.edit_configuration(path, identity.clone(), edit).await;
    let PreviewConfigurationOutcome::Draft(draft) = outcome.expect("edit") else {
        panic!("the edit was refused");
    };
    assert_eq!(draft.layers.len(), 2);
    assert_eq!(draft.layers[1].proposal.readiness.port, 5173);
    let settings = fixture.service.settings(identity).expect("settings").expect("proposal");
    assert_eq!(settings.proposal, draft.proposal);
    assert_eq!(settings.pending_approval(), Some(PreviewApproval::Configuration));
    assert_eq!(settings.proposal.start.args, ["run", "dev server", "--", "--host"]);
    assert_eq!(settings.proposal.start.line(), r#"npm run "dev server" -- --host"#);
    assert_eq!(settings.proposal.install.line(), "npm ci");
    assert_eq!(settings.proposal.readiness.port, 4000);
    let names: Vec<_> = settings
        .proposal
        .requirements
        .iter()
        .map(|requirement| (requirement.name.as_str(), requirement.seed_data))
        .collect();
    assert_eq!(names, [("SEED", true), ("API_URL", false)]);
    assert!(std::fs::read_to_string(&file).expect("saved file").contains("release/*"));
    assert_eq!(fixture.service.configuration_has_comments(path).await.expect("read"), Ok(false));
}

#[tokio::test]
async fn peer_stop_by_session_id_reaches_live_owner_and_stops_guest() {
    let launcher = Arc::new(FakeLauncher::new());
    launcher.record_ownership.store(true, Ordering::SeqCst);
    let (fixture, generation) =
        running_fixture(Arc::clone(&launcher), Arc::new(FakeClock::new())).await;
    let snapshot = {
        let launches = launcher.launches.lock().expect("launches");
        assert!(!launches.is_empty());
        launches[0].snapshot_path.parent().expect("snapshot").to_path_buf()
    };
    let store = Arc::new(store::open_peer_sql_store(fixture._data.path()).expect("peer store"));
    assert_eq!(
        store
            .get_durable_preview_session_by_id(VM_SESSION_ID.to_owned())
            .expect("VM session")
            .expect("record")
            .session
            .generation,
        generation
    );
    let peer = PreviewService::peer(Arc::clone(&store));
    let PreviewSessionOutcome::Session(queued) =
        peer.stop_by_session_id(VM_SESSION_ID).expect("request stop")
    else {
        panic!("stop request unavailable");
    };
    assert_eq!(queued.phase, PreviewPhase::Running);
    assert!(
        store
            .get_durable_preview_session(fixture.identity.clone())
            .expect("request")
            .expect("record")
            .stop_requested
    );
    let settled = tokio::time::timeout(MONITOR_TEST_DEADLINE, async {
        loop {
            let current = store
                .get_preview_session(fixture.identity.clone())
                .expect("session")
                .expect("record");
            if current.phase == PreviewPhase::Stopped {
                break current;
            }
            tokio::time::sleep(MONITOR_TEST_POLL).await;
        }
    })
    .await
    .expect("owner stopped guest");
    assert_eq!(settled.stop_reason, Some(PreviewStopReason::Cancelled));
    assert_eq!(launcher.guest.state.lock().expect("guest").stopped, 1);
    assert!(!snapshot.exists());
}

#[tokio::test]
async fn crashed_preview_fails_and_tears_down_guest_and_snapshot() {
    let launcher = Arc::new(FakeLauncher::new());
    let (fixture, _) = running_fixture(Arc::clone(&launcher), Arc::new(FakeClock::new())).await;
    let snapshot = launcher.launches.lock().expect("launches")[0]
        .snapshot_path
        .parent()
        .expect("snapshot")
        .to_path_buf();
    launcher.guest.state.lock().expect("guest").exited = true;
    let PreviewSessionOutcome::Session(failed) =
        fixture.service.session(fixture.identity).expect("session")
    else {
        panic!("session unavailable");
    };
    assert_eq!(failed.phase, PreviewPhase::Failed);
    assert_eq!(failed.failure, Some(shared_types::preview::PreviewFailure::Guest));
    assert!(!snapshot.exists());
    assert_eq!(launcher.guest.state.lock().expect("guest").stopped, 1);
}

#[tokio::test]
async fn guest_process_error_on_start_ends_session_failed_and_stops_guest() {
    let launcher = Arc::new(FakeLauncher::with_guest(Arc::new(RealProcessGuest::new())));
    let fixture = launch_fixture(Arc::clone(&launcher), Arc::new(FakeClock::new()));
    let outcome = fixture.service.start(fixture.request.clone()).await.expect("start");
    assert!(matches!(outcome, PreviewStartOutcome::Unavailable(PreviewUnavailable::GuestRuntime)));
    let session = fixture
        .store
        .get_preview_session(fixture.identity.clone())
        .expect("session")
        .expect("record");
    assert_eq!(session.phase, PreviewPhase::Failed);
    assert_eq!(session.failure, Some(shared_types::preview::PreviewFailure::Guest));
    assert!(!String::from_utf8_lossy(&session.logs).is_empty());
}

#[tokio::test]
async fn refused_guest_stop_reports_running_guest_and_snapshot_residue() {
    let launcher = Arc::new(FakeLauncher::new());
    let (fixture, generation) =
        running_fixture(Arc::clone(&launcher), Arc::new(FakeClock::new())).await;
    let snapshot = launcher.launches.lock().expect("launches")[0]
        .snapshot_path
        .parent()
        .expect("snapshot")
        .to_path_buf();
    launcher.guest.state.lock().expect("guest").refuse_stop = true;
    let PreviewSessionOutcome::Session(failed) =
        fixture.service.stop(fixture.identity.clone(), generation).expect("stop")
    else {
        panic!("stop unavailable");
    };
    assert_eq!(failed.phase, PreviewPhase::Failed);
    assert_eq!(failed.guest_running, Some(true));
    assert_eq!(failed.snapshot_residue, Some(true));
    assert!(snapshot.exists());
    {
        let mut guest = launcher.guest.state.lock().expect("guest");
        guest.guest_running_on_refusal = false;
    }
    let PreviewSessionOutcome::Session(residue) =
        fixture.service.stop(fixture.identity.clone(), generation).expect("residue stop")
    else {
        panic!("residue unavailable");
    };
    assert_eq!(residue.guest_running, Some(false));
    assert_eq!(residue.snapshot_residue, Some(true));
    assert!(snapshot.exists());
    let PreviewSessionOutcome::Session(polled) =
        fixture.service.session(fixture.identity.clone()).expect("poll after residue")
    else {
        panic!("poll unavailable");
    };
    assert_eq!(polled.guest_running, Some(false));
    assert_eq!(polled.snapshot_residue, Some(true));
    assert_eq!(polled.phase, PreviewPhase::Failed);
    launcher.guest.state.lock().expect("guest").refuse_stop = false;
    fixture.service.stop(fixture.identity, generation).expect("retry stop");
    assert!(!snapshot.exists());
}

#[tokio::test]
async fn launch_teardown_retry_stops_recorded_vm_before_removing_snapshot() {
    let launcher = Arc::new(FakeLauncher::new());
    launcher.record_ownership.store(true, Ordering::SeqCst);
    launcher.teardown_after_record.store(true, Ordering::SeqCst);
    launcher.refuse_recovery.store(true, Ordering::SeqCst);
    let fixture = launch_fixture(Arc::clone(&launcher), Arc::new(FakeClock::new()));
    let started = fixture.service.start(fixture.request.clone()).await;
    assert!(
        matches!(
            &started,
            Err(Error::LocalCheckCleanupFailed { check, .. })
                if matches!(**check, Error::MicroVmTeardown { .. })
        ),
        "{started:?}"
    );
    let snapshot = launcher.launches.lock().expect("launches")[0]
        .snapshot_path
        .parent()
        .expect("snapshot")
        .to_path_buf();
    let share = snapshot.join(format!("gitvane-preview-{VM_SESSION_ID}"));
    let store = store::open_peer_sql_store(fixture._data.path()).expect("store");
    let failed = store
        .get_preview_session(fixture.identity.clone())
        .expect("stored session")
        .expect("session");
    assert_eq!(failed.phase, PreviewPhase::Failed);
    assert!(failed.cleanup_error);
    assert!(snapshot.exists());
    assert!(share.exists());
    let pending = store.list_preview_recovery_vms().expect("VM records");
    assert_eq!(pending.len(), 1);
    let snapshots = store.list_preview_recovery_snapshots().expect("snapshot records");
    assert_eq!(snapshots.len(), 1);

    launcher.refuse_recovery.store(false, Ordering::SeqCst);
    let PreviewSessionOutcome::Session(stopped) =
        fixture.service.stop(fixture.identity.clone(), failed.generation).expect("retry stop")
    else {
        panic!("retry unavailable");
    };
    assert_eq!(stopped.phase, PreviewPhase::Stopped);
    assert!(!stopped.cleanup_error);
    assert_eq!(stopped.guest_running, Some(false));
    assert_eq!(stopped.snapshot_residue, Some(false));
    assert!(!share.exists());
    assert!(!snapshot.exists());
    let calls = launcher.recovered_with_snapshot.lock().expect("recovery calls");
    assert!(calls.len() >= 2);
    assert!(calls.iter().all(|snapshot_was_present| *snapshot_was_present));
    assert_eq!(store.list_preview_recovery_vms().expect("remaining VMs").len(), 0);
    assert_eq!(store.list_preview_recovery_snapshots().expect("remaining snapshots").len(), 0);
}

#[tokio::test]
async fn cancellation_while_guest_is_starting_stops_it_and_removes_snapshot() {
    let gate = Arc::new(LaunchGate::new());
    let mut fake = FakeLauncher::new();
    fake.gate = Some(Arc::clone(&gate));
    let launcher = Arc::new(fake);
    let fixture = launch_fixture(Arc::clone(&launcher), Arc::new(FakeClock::new()));
    let service = Arc::clone(&fixture.service);
    let request = fixture.request.clone();
    let start = tokio::spawn(async move { service.start(request).await });
    tokio::time::timeout(Duration::from_secs(5), async {
        while !gate.entered.load(Ordering::SeqCst) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("launch entered");
    let current = fixture.service.session(fixture.identity.clone()).expect("session");
    let PreviewSessionOutcome::Session(current) = current else { panic!("session unavailable") };
    assert_eq!(current.phase, PreviewPhase::Starting);
    fixture.service.stop(fixture.identity.clone(), current.generation).expect("cancel");
    gate.release();
    let outcome = start.await.expect("task").expect("outcome");
    assert_eq!(
        outcome,
        shared_types::preview::PreviewStartOutcome::Unavailable(PreviewUnavailable::Session)
    );
    let PreviewSessionOutcome::Session(stopped) =
        fixture.service.session(fixture.identity).expect("session")
    else {
        panic!("session unavailable");
    };
    assert_eq!(stopped.phase, PreviewPhase::Stopped);
    assert_eq!(launcher.guest.state.lock().expect("guest").stopped, 1);
    let launches = launcher.launches.lock().expect("launches");
    assert_eq!(launches.len(), 1);
    assert!(!launches[0].snapshot_path.parent().expect("snapshot").exists());
}

struct BundleImageLauncher {
    root: PathBuf,
}

impl PreviewGuestLauncher for BundleImageLauncher {
    fn preflight(&self) -> shared_errors::Result<Vec<PreviewUnavailable>> {
        self.managed_images()?;
        Ok(Vec::new())
    }

    fn managed_images(
        &self,
    ) -> shared_errors::Result<std::collections::BTreeMap<&'static str, String>> {
        workspace_runtime::agent_run_microvm::MicroVmBundle::locate(&self.root, &self.root)?
            .replaceable_preview_launcher()
            .managed_images()
    }

    fn launch(
        &self,
        _request: PreviewLaunchRequest<'_>,
        _record: &dyn Fn(agents::microvm::preview::PreviewVmOwnership) -> shared_errors::Result<()>,
    ) -> shared_errors::Result<Arc<dyn PreviewGuest>> {
        unreachable!()
    }
}

#[tokio::test]
async fn preview_configuration_offers_install_for_a_corrupt_image() {
    let fixture = launch_fixture(Arc::new(FakeLauncher::new()), Arc::new(FakeClock::new()));
    std::fs::create_dir(fixture._data.path().join("guest-image")).unwrap();
    std::fs::write(fixture._data.path().join("guest-image/manifest.json"), []).unwrap();
    let service = PreviewService::with_launcher_and_clock(
        Arc::clone(&fixture.store),
        Arc::new(BundleImageLauncher { root: fixture._data.path().to_path_buf() }),
        Arc::new(FakeClock::new()),
        Arc::new(InstalledGuestLayers),
    );
    let outcome = service
        .read_configuration(&fixture.request.repository_path, &fixture.identity, false)
        .await
        .unwrap();
    assert_eq!(
        outcome,
        PreviewConfigurationOutcome::Unavailable(PreviewUnavailable::GuestImageInvalid)
    );
}

#[tokio::test]
async fn preview_open_retains_the_preflight_error_alongside_open_data() {
    let fixture = launch_fixture_with_configuration(
        Arc::new(FakeLauncher::new()),
        Arc::new(FakeClock::new()),
        false,
    );
    let service = PreviewService::with_launcher_and_clock(
        Arc::clone(&fixture.store),
        Arc::new(BundleImageLauncher { root: fixture._data.path().to_path_buf() }),
        Arc::new(FakeClock::new()),
        Arc::new(InstalledGuestLayers),
    );
    let expected = service.preflight().await.unwrap_err();
    let common = git_engine::repository_metadata(&fixture.request.repository_path).unwrap();
    let opened = service
        .open_review(
            common.common(),
            &fixture.request.repository_path,
            &fixture.identity.pull_request_id,
            &fixture.identity.revision,
        )
        .await
        .unwrap();
    let workspace_runtime::preview::PreviewReview::Opened(opened) = opened else {
        panic!("review unavailable");
    };
    assert_eq!(opened.identity, fixture.identity);
    assert!(opened.settings.is_none());
    assert_eq!(opened.session, PreviewSessionOutcome::Absent);
    let error = opened.preflight_error.unwrap();
    assert_eq!(error.code(), expected.code());
    assert_eq!(error.class(), expected.class());
    assert_eq!(error.to_string(), expected.to_string());
}

struct StalledGuestLayers(Arc<tokio::sync::Notify>);

impl PreviewGuestLayers for StalledGuestLayers {
    fn ensure<'a>(&'a self, _layers: &'a [&'static str]) -> GuestLayerProvision<'a> {
        Box::pin(async move {
            self.0.notify_one();
            std::future::pending().await
        })
    }
}

#[tokio::test]
async fn stopping_every_preview_ends_a_start_that_is_still_fetching_guest_files() {
    let launcher = Arc::new(FakeLauncher::new());
    let fixture = launch_fixture(Arc::clone(&launcher), Arc::new(FakeClock::new()));
    let fetching = Arc::new(tokio::sync::Notify::new());
    let service = PreviewService::with_launcher_and_clock(
        Arc::clone(&fixture.store),
        launcher,
        Arc::new(FakeClock::new()),
        Arc::new(StalledGuestLayers(Arc::clone(&fetching))),
    );
    let (starter, request) = (service.clone(), fixture.request.clone());
    let starting = tokio::spawn(async move { starter.start(request).await });
    fetching.notified().await;

    service.stop_all().await.expect("stop all");

    let outcome = tokio::time::timeout(Duration::from_secs(30), starting)
        .await
        .expect("the start ends")
        .expect("start task")
        .expect("start outcome");
    assert_eq!(outcome, PreviewStartOutcome::Unavailable(PreviewUnavailable::Session));
    assert_eq!(
        service.session(fixture.identity.clone()).expect("session"),
        PreviewSessionOutcome::Absent
    );
}

#[test]
fn the_base_takes_the_head_configuration_and_still_needs_its_own_approval() {
    let fixture = launch_fixture(Arc::new(FakeLauncher::new()), Arc::new(FakeClock::new()));
    let head = fixture.identity.clone();
    let base = PreviewIdentity { revision: "b".repeat(PREVIEW_OID_BYTES), ..head.clone() };

    fixture.service.copy_configuration(head.clone(), base.clone()).expect("copy");

    let copied = fixture.service.settings(base.clone()).expect("read").expect("settings");
    let source = fixture.service.settings(head).expect("read").expect("settings");
    assert_eq!(copied.proposal, source.proposal);
    assert_eq!(copied.local_authorization, None);
    let other = PreviewIdentity { pull_request_id: "55".repeat(16), ..base.clone() };
    fixture.service.copy_configuration(base, other).expect_err("another pull request");
}

const COMPOSE: &str = "services:\n  web:\n    build: ./web\n    ports: [\"8080:5173\"]\n    environment:\n      API_URL: http://localhost:8081\n    depends_on: [db]\n  db:\n    image: postgres:16\n";

#[tokio::test]
async fn a_pull_request_reads_only_the_kept_values_it_was_shown() {
    let fixture = launch_fixture_from(
        Arc::new(FakeLauncher::new()),
        Arc::new(FakeClock::new()),
        false,
        &[
            (
                "compose.yaml",
                "services:\n  db:\n    image: postgres:16\n    environment:\n      KEY: ${SIGNING_KEY:?set it}\n",
            ),
            ("web/package.json", "{\"scripts\":{\"dev\":\"vite\"}}"),
        ],
    );
    let identity = fixture.identity.clone();
    let kept = store::StoredPreviewSetup {
        repository_identity: identity.repository_identity.clone(),
        taken_values: ["SIGNING_KEY", "OTHER_KEY"].map(str::to_owned).into(),
        ..store::StoredPreviewSetup::default()
    };
    fixture.store.keep_preview_setup(&kept).expect("kept");
    let change = PreviewSetupChange { release: true, ..PreviewSetupChange::default() };
    let path = &fixture.request.repository_path;

    let setup = fixture.service.save_setup(path, &identity, change).await.expect("saved");

    assert!(setup.released);
    let held = fixture.store.preview_setup(&identity.repository_identity).expect("read");
    let shown = std::collections::BTreeSet::from(["SIGNING_KEY".to_owned()]);
    let released = std::collections::BTreeMap::from([(identity.pull_request_id, shown)]);
    assert_eq!(held.expect("setup").released_to, released);
}

struct FakeServiceStarter {
    refusal: Option<PreviewUnavailable>,
    builds_until_stopped: bool,
}

impl PreviewServiceStarter for FakeServiceStarter {
    fn prepare<'a>(
        &'a self,
        plan: &'a PreviewImagePlan,
        sources: PreviewServiceSources,
        stopped: LayerBuildStopped,
    ) -> PreviewServicesPreparation<'a> {
        let names = plan.services.iter().map(|service| service.name.clone()).collect();
        Box::pin(async move {
            if let Some(reason) = self.refusal {
                return Ok(Err(reason));
            }
            if self.builds_until_stopped {
                while !stopped() {
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                }
                return Err(shared_errors::Error::PreviewStartStopped);
            }
            (sources.output)(b"gitvane: building the service db\n");
            let directory = sources.directory;
            let disk = GuestLayerDisk::new(
                "user".to_owned(),
                PathBuf::from("/unused/services.squashfs"),
                [0; 32],
                1,
            );
            Ok(Ok(PreviewServicesLaunch {
                disk,
                plan: Vec::new(),
                names,
                directory,
                ports: Vec::new(),
                state: None,
                script: None,
            }))
        })
    }
}

fn services_fixture(
    launcher: Arc<FakeLauncher>,
    refusal: Option<PreviewUnavailable>,
) -> LaunchFixture {
    let starter = FakeServiceStarter { refusal, builds_until_stopped: false };
    services_fixture_with(launcher, starter, COMPOSE)
}

fn services_fixture_with(
    launcher: Arc<FakeLauncher>,
    starter: FakeServiceStarter,
    compose: &str,
) -> LaunchFixture {
    let mut fixture = launch_fixture_from(
        Arc::clone(&launcher),
        Arc::new(FakeClock::new()),
        false,
        &[("compose.yaml", compose), ("web/package.json", "{\"scripts\":{\"dev\":\"vite\"}}")],
    );
    configure_services(&fixture, fixture.identity.clone());
    fixture.service = Arc::new(
        PreviewService::with_launcher_and_clock(
            Arc::clone(&fixture.store),
            launcher,
            Arc::new(FakeClock::new()),
            Arc::new(InstalledGuestLayers),
        )
        .with_service_starter(Arc::new(starter)),
    );
    fixture
}

fn configure_services(fixture: &LaunchFixture, identity: PreviewIdentity) {
    let PreviewConfigurationOutcome::Draft(draft) = preview_configuration(
        &fixture.request.repository_path,
        &identity.revision,
        &shared_types::repository_configuration::ResolutionContext::default(),
        &|_| Some(IMAGE.to_owned()),
        false,
        None,
        &PreviewSetupChoices::default(),
    ) else {
        panic!("expected a detected draft");
    };
    let mut recipe = draft.proposal.recipe;
    for service in recipe.iter_mut().flat_map(|recipe| &mut recipe.services) {
        service.refusals.clear();
    }
    let configured = PreviewProposal { recipe, ..proposal() };
    put_proposal(&fixture.store, identity.clone(), configured.clone()).expect("proposal");
    fixture
        .service
        .authorize(
            identity,
            shared_types::preview::PreviewLocalAuthorization {
                proposal_sha256: configured.digest().expect("digest"),
                secret_refs: Vec::new(),
                allowed_requirements: Vec::new(),
                allowed_hosts: Vec::new(),
            },
        )
        .expect("authorization");
}

#[tokio::test]
async fn a_preview_hands_its_backend_services_to_a_larger_machine() {
    let launcher = Arc::new(FakeLauncher::new());
    let fixture = services_fixture(Arc::clone(&launcher), None);
    let outcome = fixture.service.start(fixture.request.clone()).await.expect("start");
    let PreviewStartOutcome::Session(session) = outcome else {
        panic!("expected running session, got {outcome:?}");
    };
    {
        let launches = launcher.launches.lock().expect("launches");
        assert_eq!(launches[0].services, Some((vec!["db".to_owned()], "web".to_owned())));
        assert_eq!(
            launches[0].limits.memory_bytes,
            preview_services_vm_memory_bytes(Some(u64::MAX))
        );
        assert_eq!(launches[0].limits.disk_bytes, PREVIEW_SERVICES_VM_DISK_BYTES);
        let frontend = launches[0].frontend.as_ref().expect("frontend settings");
        assert_eq!(frontend.environment[0].0, "API_URL");
        assert_eq!(frontend.environment[0].1.expose(), "http://localhost:8081");
        assert_eq!(frontend.ports[0].published, Some(8080));
        assert_eq!(frontend.ports[0].container, 5173);
    }
    let PreviewSessionOutcome::Session(running) =
        fixture.service.session(fixture.identity.clone()).expect("session")
    else {
        panic!("session unavailable");
    };
    assert!(running.logs.starts_with(b"gitvane: building the service db\n"));
    fixture.service.stop(fixture.identity, session.generation).expect("stop");
}

#[tokio::test]
async fn the_second_side_with_services_waits_for_the_first_to_stop() {
    let launcher = Arc::new(FakeLauncher::new());
    let fixture = services_fixture(Arc::clone(&launcher), None);
    let base = PreviewIdentity { revision: fixture.base.clone(), ..fixture.identity.clone() };
    configure_services(&fixture, base.clone());
    let pair = [fixture.identity.clone(), base];
    let path = fixture.request.repository_path.as_str();
    let outcome = fixture.service.start_pair(path, pair, 2).await.expect("pair");
    let PreviewPairStart::Started(sessions) = outcome else {
        panic!("expected the first side to stay, got {outcome:?}");
    };
    assert!(matches!(sessions[0].session, PreviewSessionOutcome::Session(_)));
    assert!(matches!(
        sessions[1].session,
        PreviewSessionOutcome::Unavailable(PreviewUnavailable::ServicesRunning)
    ));
    assert_eq!(launcher.launches.lock().expect("launches").len(), 1);
    assert_eq!(launcher.guest.state.lock().expect("guest").stopped, 0);
    fixture.service.stop_all().await.expect("stop");
}

#[tokio::test]
async fn services_the_installed_image_cannot_run_are_refused_before_the_start() {
    let launcher = Arc::new(FakeLauncher::new());
    let refusal = PreviewUnavailable::ServiceGuestImage;
    let fixture = services_fixture(Arc::clone(&launcher), Some(refusal));
    let outcome = fixture.service.start(fixture.request.clone()).await.expect("start");
    assert!(matches!(outcome, PreviewStartOutcome::Unavailable(reason) if reason == refusal));
    assert!(launcher.launches.lock().expect("launches").is_empty());
}

#[tokio::test]
async fn stop_interrupts_a_running_disk_build() {
    let launcher = Arc::new(FakeLauncher::new());
    let starter = FakeServiceStarter { refusal: None, builds_until_stopped: true };
    let fixture = services_fixture_with(Arc::clone(&launcher), starter, COMPOSE);
    let service = Arc::clone(&fixture.service);
    let request = fixture.request.clone();
    let start = tokio::spawn(async move { service.start(request).await });
    let generation = loop {
        if let PreviewSessionOutcome::Session(session) =
            fixture.service.session(fixture.identity.clone()).expect("session")
        {
            break session.generation;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    };
    fixture.service.stop(fixture.identity.clone(), generation).expect("stop");
    let outcome = start.await.expect("join").expect("start");
    assert!(matches!(outcome, PreviewStartOutcome::Unavailable(PreviewUnavailable::Session)));
    assert!(launcher.launches.lock().expect("launches").is_empty());
}

#[tokio::test]
async fn a_service_this_version_refuses_is_named() {
    let launcher = Arc::new(FakeLauncher::new());
    let starter = FakeServiceStarter { refusal: None, builds_until_stopped: false };
    let compose = COMPOSE.replace("postgres:16", "postgres:16\n    privileged: true");
    let fixture = services_fixture_with(Arc::clone(&launcher), starter, &compose);
    let error = fixture.service.start(fixture.request.clone()).await.expect_err("refused");
    assert!(
        matches!(&error, shared_errors::Error::PreviewServiceRefused { service, .. } if service == "db")
    );
    assert!(launcher.launches.lock().expect("launches").is_empty());
}

#[tokio::test]
async fn services_are_refused_without_the_memory_they_need() {
    let mut fake = FakeLauncher::new();
    fake.memory_bytes = PREVIEW_SERVICES_VM_MEMORY_BYTES - 1;
    let launcher = Arc::new(fake);
    let fixture = services_fixture(Arc::clone(&launcher), None);
    let outcome = fixture.service.start(fixture.request.clone()).await.expect("start");
    assert!(matches!(outcome, PreviewStartOutcome::Unavailable(PreviewUnavailable::ServiceMemory)));
    assert!(launcher.launches.lock().expect("launches").is_empty());
}

#[tokio::test]
async fn a_failed_service_is_named_and_keeps_its_log() {
    let mut fake = FakeLauncher::new();
    fake.failing_service = Some("db");
    let fixture = services_fixture(Arc::new(fake), None);
    fixture.service.start(fixture.request.clone()).await.expect_err("the service fails");
    let PreviewSessionOutcome::Session(session) =
        fixture.service.session(fixture.identity).expect("session")
    else {
        panic!("session unavailable");
    };
    assert_eq!(session.failure, Some(shared_types::preview::PreviewFailure::Service));
    let built = b"gitvane: building the service db\n[db] refused to start\n";
    assert!(session.logs.starts_with(built));
}
