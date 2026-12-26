use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use agents::{ContainedWorkerBackend, LeaseService, SystemLeaseClock};
use git_engine::{CredentialRequest, CredentialSource, GitCredential, StructuralPolicy};
use git_fixtures::{commit_blob_tree, signature};
use shared_errors::{Error, ReleaseRejection};
use shared_types::RepositoryAgentChoice;
use shared_types::agent_runtime::IsolationClass;
use shared_types::branch_integration::BranchIntegrationRequest;
use shared_types::flow::{FlowDefinition, FlowExecution, FlowExecutionState, FlowNodeType};
use shared_types::local_checks::LocalCheckResult;
use shared_types::release_flow::{
    FlowReleaseSettings, PromoteBranchOutcome, PromoteBranchRequest, PromotionMode, ReleaseAction,
    ReleaseAddress, ReleaseEffect, ReleasePlanRequest, ReleasePreview, ReleasePushHook,
};
use shared_types::{PushOutcome, PushRefspecRequest, TagCreateOutcome, TagCreateRequest};
use tokio::sync::Notify;
use workspace_runtime::agent_runs::set_repository_choice;
use workspace_runtime::flow_execution::FlowProgress;
use workspace_runtime::flow_service::FlowService;
use workspace_runtime::flows::{self, RELEASE_FLOW_ID};
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::lease_gate::LeaseMutationAdmission;
use workspace_runtime::mutations::{MutationAdmission, MutationGuard, MutationOperation};
use workspace_runtime::release_execution::ReleaseFlowRunner;
use workspace_runtime::release_host::{
    ReleaseCommandRequest, ReleaseFuture, ReleaseHost, ReleaseRefState,
};
use workspace_runtime::release_local::{LocalReleaseHost, ReleaseJobs};
use workspace_runtime::release_service::{
    ReleasePullRequestOffer, ReleaseStart, command_digest, pull_request_offer, settled_results,
};
use workspace_runtime::repository_scope::RepositoryAdmission;
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};
use workspace_runtime::transport::TransportOperation;

use crate::memory_key_vault::memory_vault;

const TAG: &str = "v1.0.0";

const LEASES: usize = 8;
const TRANSPORT: &str = "transport";

fn no_micro_vm() -> Result<Option<Arc<dyn ContainedWorkerBackend>>, Error> {
    Ok(None)
}

struct NoCredentials;

impl CredentialSource for NoCredentials {
    fn credential(&self, request: &CredentialRequest) -> Result<GitCredential, Error> {
        Err(Error::MissingCredential { host: request.remote().host().to_string(), username: None })
    }
}

struct Fixture {
    root: tempfile::TempDir,
    repo: git2::Repository,
    store: Arc<store::SqlStore>,
}

impl Fixture {
    async fn new() -> Self {
        let root = tempfile::tempdir().expect("directory");
        git2::Repository::init_bare(root.path().join("remote.git")).expect("remote");
        let repo = git2::Repository::init(root.path().join("work")).expect("repository");
        let mut config = repo.config().expect("config");
        config.set_str("user.name", "Fixture").expect("name");
        config.set_str("user.email", "fixture@example.test").expect("email");
        config.set_bool("commit.gpgsign", false).expect("commit signing");
        config.set_bool("tag.gpgsign", false).expect("tag signing");
        repo.set_head("refs/heads/work").expect("head");
        let url = root.path().join("remote.git");
        let mut remote = repo.remote("origin", url.to_str().expect("path")).expect("add remote");
        {
            let base = commit(&repo, "refs/heads/main", &[], "file.txt", "base\n");
            for name in ["refs/heads/staging", "refs/heads/dev", "refs/heads/work"] {
                repo.reference(name, base, true, "fixture").expect("branch");
            }
            commit(&repo, "refs/heads/dev", &[base], "file.txt", "next\n");
            remote
                .push(
                    &[
                        "refs/heads/main:refs/heads/main",
                        "refs/heads/staging:refs/heads/staging",
                        "refs/heads/dev:refs/heads/dev",
                    ],
                    None,
                )
                .expect("publish");
        }
        drop(remote);
        let store =
            Arc::new(store::open_peer_sql_store(&root.path().join("state")).expect("store"));
        flows::ensure_builtin(&store).await.expect("flows");
        Self { root, repo, store }
    }

    fn path(&self) -> String {
        self.root.path().join("work").to_str().expect("path").to_owned()
    }

    fn remote(&self) -> git2::Repository {
        git2::Repository::open_bare(self.remote_path()).expect("remote")
    }

    fn remote_path(&self) -> PathBuf {
        self.root.path().join("remote.git")
    }

    fn tip(&self, name: &str) -> git2::Oid {
        self.repo.refname_to_id(name).expect("tip")
    }

    fn service(&self) -> FlowService {
        self.service_with(Arc::new(self.host(self.jobs())))
    }

    fn host(&self, jobs: ReleaseJobs) -> LocalReleaseHost {
        LocalReleaseHost::new(
            self.path(),
            Arc::new(NoCredentials),
            Arc::clone(&self.store),
            no_micro_vm,
            jobs,
        )
    }

    fn jobs(&self) -> ReleaseJobs {
        let scope = Arc::new(RepositoryScope::default());
        let path = PathBuf::from(self.path());
        let identity = repository_identity_from_directory(&path).expect("identity");
        scope.grant_repository_identity(identity, &path, GrantSource::UserDialog).expect("grant");
        let leases = LeaseService::new(LEASES, Arc::new(SystemLeaseClock)).expect("leases");
        ReleaseJobs {
            gate: Arc::new(LeaseMutationAdmission::new(Arc::clone(&scope), Arc::new(leases))),
            scope,
            scheduler: Arc::new(GitScheduler::new(Default::default()).expect("scheduler")),
            vault: memory_vault(),
            data_dir: self.root.path().join("data"),
        }
    }

    fn service_with(&self, host: Arc<dyn ReleaseHost>) -> FlowService {
        FlowService::new(Arc::clone(&self.store), Arc::new(ReleaseFlowRunner::new(host)))
    }

    async fn start(&self, flow: &str) -> Result<FlowExecution, Error> {
        let service = self.service();
        let (_, digest) = service
            .preview_release(&self.host(self.jobs()), flow.to_owned(), 1, Some(TAG.to_owned()))
            .await?;
        service
            .start_release(
                &self.host(self.jobs()),
                ReleaseStart {
                    flow_id: flow.to_owned(),
                    version: 1,
                    repository_path: self.path(),
                    tag_name: Some(TAG.to_owned()),
                    digest,
                    commands: Vec::new(),
                },
            )
            .await
    }
}

fn commit(
    repo: &git2::Repository,
    reference: &str,
    parents: &[git2::Oid],
    file: &str,
    body: &str,
) -> git2::Oid {
    let signature = signature("Fixture", "fixture@example.test");
    commit_blob_tree(repo, Some(reference), parents, &[(file, body)], body, &signature)
}

fn effects(execution: &FlowExecution) -> Vec<(&str, &ReleaseEffect)> {
    let run = execution.release.as_deref().expect("release run");
    run.results.iter().map(|result| (result.node_id.as_str(), &result.effect)).collect()
}

fn promotions(execution: &FlowExecution, node: &str) -> usize {
    effects(execution)
        .into_iter()
        .filter(|(id, effect)| *id == node && matches!(effect, ReleaseEffect::Promoted { .. }))
        .count()
}

#[tokio::test]
async fn release_promotes_tags_and_pushes_the_tag_object() {
    let fixture = Fixture::new().await;
    let next = fixture.tip("refs/heads/dev");
    let execution = fixture.start(RELEASE_FLOW_ID).await.expect("release");
    assert_eq!(execution.state, FlowExecutionState::Completed);
    let remote = fixture.remote();
    assert_eq!(remote.refname_to_id("refs/heads/main").expect("main"), next);
    assert_eq!(remote.refname_to_id("refs/heads/staging").expect("staging"), next);
    let object = fixture.tip("refs/tags/v1.0.0");
    assert_eq!(remote.refname_to_id("refs/tags/v1.0.0").expect("tag"), object);
    assert_eq!(remote.find_tag(object).expect("tag object").target_id(), next);

    let (preview, digest) = fixture
        .service()
        .preview_release(&fixture.host(fixture.jobs()), RELEASE_FLOW_ID.to_owned(), 1, None)
        .await
        .expect("second preview");
    assert!(preview.blocks.is_empty());
    assert!(preview.commits.is_empty());
    let again = fixture
        .service()
        .start_release(
            &fixture.host(fixture.jobs()),
            ReleaseStart {
                flow_id: RELEASE_FLOW_ID.to_owned(),
                version: 1,
                repository_path: fixture.path(),
                tag_name: None,
                digest,
                commands: Vec::new(),
            },
        )
        .await
        .expect("nothing to promote");
    assert_eq!(again.state, FlowExecutionState::Completed);
    let unchanged = effects(&again)
        .into_iter()
        .filter(|(_, effect)| matches!(effect, ReleaseEffect::NothingToPromote { .. }))
        .count();
    assert_eq!(unchanged, 2);
}

#[tokio::test]
async fn a_target_that_moved_after_the_preview_stops_the_release() {
    let fixture = Fixture::new().await;
    let service = fixture.service();
    let (_, digest) = service
        .preview_release(
            &fixture.host(fixture.jobs()),
            RELEASE_FLOW_ID.to_owned(),
            1,
            Some(TAG.to_owned()),
        )
        .await
        .expect("preview");
    let before = fixture.tip("refs/heads/staging");
    let moved = commit(&fixture.repo, "refs/heads/staging", &[before], "other.txt", "moved\n");
    assert!(matches!(
        service
            .start_release(
                &fixture.host(fixture.jobs()),
                ReleaseStart {
                    flow_id: RELEASE_FLOW_ID.to_owned(),
                    version: 1,
                    repository_path: fixture.path(),
                    tag_name: Some(TAG.to_owned()),
                    digest,
                    commands: Vec::new()
                }
            )
            .await,
        Err(Error::Release { reason: ReleaseRejection::PlanChanged {} })
    ));
    assert_eq!(fixture.tip("refs/heads/staging"), moved);
    assert!(fixture.repo.refname_to_id("refs/tags/v1.0.0").is_err());
}

#[tokio::test]
async fn an_existing_tag_blocks_the_release() {
    let fixture = Fixture::new().await;
    let other = fixture.tip("refs/heads/main");
    fixture.repo.reference("refs/tags/v1.0.0", other, false, "fixture").expect("tag");
    assert!(matches!(
        fixture.start(RELEASE_FLOW_ID).await,
        Err(Error::Release { reason: ReleaseRejection::TagExists { .. } })
    ));
    assert_eq!(fixture.tip("refs/heads/staging"), other);
}

#[tokio::test]
async fn a_new_service_repeats_the_failed_step_only() {
    let fixture = Fixture::new().await;
    let away = fixture.root.path().join("away.git");
    let mut definition = flows::release_definition();
    definition.id = "without-fetch".to_owned();
    definition.nodes.retain(|node| node.kind != FlowNodeType::ReleaseFetch);
    definition.edges.retain(|edge| edge.from != "fetch" && edge.to != "fetch");
    definition.edges.push(shared_types::flow::FlowEdge {
        from: "package".to_owned(),
        outcome: "received".to_owned(),
        to: "staging".to_owned(),
    });
    save(&fixture, &definition).await;
    let service = fixture.service();
    let (_, digest) = service
        .preview_release(
            &fixture.host(fixture.jobs()),
            definition.id.clone(),
            1,
            Some(TAG.to_owned()),
        )
        .await
        .expect("preview");
    std::fs::rename(fixture.remote_path(), &away).expect("hide remote");
    let failed = service
        .start_release(
            &fixture.host(fixture.jobs()),
            ReleaseStart {
                flow_id: definition.id.clone(),
                version: 1,
                repository_path: fixture.path(),
                tag_name: Some(TAG.to_owned()),
                digest,
                commands: Vec::new(),
            },
        )
        .await
        .expect("stopped release");
    assert_eq!(failed.state, FlowExecutionState::Unavailable);
    std::fs::rename(&away, fixture.remote_path()).expect("restore remote");
    drop(service);
    let finished = fixture
        .service()
        .resume_release(
            &fixture.host(fixture.jobs()),
            failed.id.clone(),
            failed.revision,
            None,
            Vec::new(),
        )
        .await
        .expect("resume");
    assert_eq!(finished.state, FlowExecutionState::Completed);
    assert_eq!(promotions(&finished, "staging"), 1);
    assert_eq!(promotions(&finished, "main"), 1);
}

async fn save(fixture: &Fixture, definition: &FlowDefinition) {
    fixture.store.create_flow(definition.clone()).await.expect("flow");
    fixture.store.save_flow_version(definition.id.clone(), flows::validate).await.expect("version");
}

fn three_promotions() -> FlowDefinition {
    let mut definition = flows::release_definition();
    definition.id = "three".to_owned();
    for (id, from, to, mode) in [
        ("staging", "dev", "qa", PromotionMode::FastForwardOnly),
        ("main", "qa", "staging", PromotionMode::MergeCommit),
        ("tag", "staging", "main", PromotionMode::MergeCommit),
    ] {
        let node = definition.nodes.iter_mut().find(|node| node.id == id).expect("release node");
        node.kind = FlowNodeType::ReleasePromote;
        node.settings.release = Some(FlowReleaseSettings::Promote {
            remote: "origin".to_owned(),
            from: from.to_owned(),
            to: to.to_owned(),
            mode,
        });
    }
    definition
}

fn resolve_conflict(fixture: &Fixture, stopped: &FlowExecution) {
    let (session, worktree) = effects(stopped)
        .into_iter()
        .find_map(|(_, effect)| match effect {
            ReleaseEffect::ConflictOpened { session, worktree_path, .. } => {
                Some((session.as_ref().clone(), worktree_path.clone()))
            }
            _ => None,
        })
        .expect("conflict");
    let resolved = git2::Repository::open(&worktree).expect("worktree");
    std::fs::write(PathBuf::from(&worktree).join("file.txt"), "both\n").expect("resolve");
    let mut index = resolved.index().expect("index");
    index.add_path(std::path::Path::new("file.txt")).expect("add");
    index.write().expect("write index");
    git_engine::continue_branch_integration_merge(
        &fixture.path(),
        &worktree,
        &session,
        StructuralPolicy::Disabled,
    )
    .expect("continue");
}

#[tokio::test]
async fn a_conflict_opens_while_the_source_branch_is_checked_out() {
    let fixture = Fixture::new().await;
    let base = fixture.tip("refs/heads/main");
    let source = fixture.tip("refs/heads/dev");
    let ours = commit(&fixture.repo, "refs/heads/staging", &[base], "file.txt", "staging\n");
    fixture.repo.set_head("refs/heads/dev").expect("head");
    fixture
        .repo
        .checkout_head(Some(git2::build::CheckoutBuilder::new().force()))
        .expect("checkout");
    let mut definition = flows::release_definition();
    definition.id = "merged-staging".to_owned();
    let node = definition.nodes.iter_mut().find(|node| node.id == "staging").expect("staging");
    node.settings.release = Some(FlowReleaseSettings::Promote {
        remote: "origin".to_owned(),
        from: "dev".to_owned(),
        to: "staging".to_owned(),
        mode: PromotionMode::MergeCommit,
    });
    save(&fixture, &definition).await;
    let stopped = fixture.start(&definition.id).await.expect("stopped release");
    assert_eq!(stopped.state, FlowExecutionState::Unavailable);
    assert_eq!(fixture.tip("refs/heads/staging"), ours);
    assert_eq!(fixture.tip("refs/heads/dev"), source);
    resolve_conflict(&fixture, &stopped);
    let service = fixture.service();
    let waiting = service
        .resume_release(
            &fixture.host(fixture.jobs()),
            stopped.id,
            stopped.revision,
            None,
            Vec::new(),
        )
        .await
        .expect("continue release");
    assert_eq!(waiting.state, FlowExecutionState::Unavailable);
    assert_eq!(fixture.remote().refname_to_id("refs/heads/main").expect("main"), base);
    let (_, digest) = service
        .preview_remaining(&fixture.host(fixture.jobs()), waiting.id.clone())
        .await
        .expect("rest");
    let finished = service
        .resume_release(
            &fixture.host(fixture.jobs()),
            waiting.id,
            waiting.revision,
            Some(digest),
            Vec::new(),
        )
        .await
        .expect("finish release");
    assert_eq!(finished.state, FlowExecutionState::Completed);
    let merged = fixture.tip("refs/heads/staging");
    assert_eq!(fixture.remote().refname_to_id("refs/heads/main").expect("main"), merged);
    assert_eq!(fixture.tip("refs/heads/dev"), source);
}

#[tokio::test]
async fn a_restart_after_the_upload_is_interrupted_and_continues() {
    let fixture = Fixture::new().await;
    let next = fixture.tip("refs/heads/dev");
    let uploaded = Arc::new(Notify::new());
    let host = Arc::new(ChangedPush {
        inner: fixture.host(fixture.jobs()),
        push: PushChange::StopAfterUpload(Arc::clone(&uploaded)),
    });
    let service = fixture.service_with(host);
    tokio::select! {
        _ = run(&service, &fixture, RELEASE_FLOW_ID) => panic!("the release finished"),
        () = uploaded.notified() => {}
    }
    assert_eq!(fixture.remote().refname_to_id("refs/heads/staging").expect("staging"), next);
    let service = fixture.service();
    let stored = service.list(RELEASE_FLOW_ID.to_owned()).await.expect("executions");
    let interrupted = service.get(stored[0].id.clone()).await.expect("interrupted");
    assert_eq!(interrupted.state, FlowExecutionState::Interrupted);
    let (_, digest) = service
        .preview_remaining(&fixture.host(fixture.jobs()), interrupted.id.clone())
        .await
        .expect("rest");
    let finished = service
        .resume_release(
            &fixture.host(fixture.jobs()),
            interrupted.id,
            interrupted.revision,
            Some(digest),
            Vec::new(),
        )
        .await
        .expect("finish release");
    assert_eq!(finished.state, FlowExecutionState::Completed);
    assert_eq!(promotions(&finished, "staging"), 1);
    assert_eq!(promotions(&finished, "main"), 1);
    assert!(effects(&finished).iter().any(|(_, effect)| matches!(
        effect,
        ReleaseEffect::Pushed { ref_name, found_done: true, .. } if ref_name == "refs/heads/staging"
    )));
    assert_eq!(fixture.remote().refname_to_id("refs/heads/main").expect("main"), next);
}

#[tokio::test]
async fn a_conflict_in_the_second_promotion_stops_and_continues_after_resolving() {
    let fixture = Fixture::new().await;
    let base = fixture.tip("refs/heads/main");
    fixture.repo.reference("refs/heads/qa", base, false, "fixture").expect("qa");
    let ours = commit(&fixture.repo, "refs/heads/staging", &[base], "file.txt", "staging\n");
    let definition = three_promotions();
    save(&fixture, &definition).await;
    let stopped = fixture.start(&definition.id).await.expect("stopped release");
    assert_eq!(stopped.state, FlowExecutionState::Unavailable);
    assert_eq!(fixture.tip("refs/heads/qa"), fixture.tip("refs/heads/dev"));
    assert_eq!(fixture.tip("refs/heads/staging"), ours);
    assert_eq!(fixture.tip("refs/heads/main"), base);
    resolve_conflict(&fixture, &stopped);

    let waiting = fixture
        .service()
        .resume_release(
            &fixture.host(fixture.jobs()),
            stopped.id.clone(),
            stopped.revision,
            None,
            Vec::new(),
        )
        .await
        .expect("continue release");
    assert_eq!(waiting.state, FlowExecutionState::Unavailable);
    assert_eq!(promotions(&waiting, "main"), 1);
    assert_eq!(fixture.remote().refname_to_id("refs/heads/main").expect("main"), base);
    let service = fixture.service();
    let (_, digest) = service
        .preview_remaining(&fixture.host(fixture.jobs()), waiting.id.clone())
        .await
        .expect("rest");
    let finished = service
        .resume_release(
            &fixture.host(fixture.jobs()),
            waiting.id.clone(),
            waiting.revision,
            Some(digest),
            Vec::new(),
        )
        .await
        .expect("finish release");
    assert_eq!(finished.state, FlowExecutionState::Completed);
    assert_eq!(promotions(&finished, "staging"), 1);
    assert_eq!(promotions(&finished, "main"), 1);
    assert_eq!(promotions(&finished, "tag"), 1);
    let remote = fixture.remote();
    for name in ["refs/heads/qa", "refs/heads/staging", "refs/heads/main"] {
        assert_eq!(remote.refname_to_id(name).expect("pushed"), fixture.tip(name), "{name}");
    }
}

struct RecordingGate {
    inner: Arc<dyn MutationAdmission>,
    refused: Option<&'static str>,
    held: Mutex<Vec<&'static str>>,
}

impl RecordingGate {
    fn note(&self, name: &'static str) -> Result<(), Error> {
        self.held.lock().expect("held").push(name);
        if self.refused == Some(name) {
            return Err(Error::Validation { reason: "held by another job".to_owned() });
        }
        Ok(())
    }

    fn count(&self, name: &str) -> usize {
        self.held.lock().expect("held").iter().filter(|held| **held == name).count()
    }
}

impl MutationAdmission for RecordingGate {
    fn try_acquire(
        &self,
        admission: Arc<RepositoryAdmission>,
    ) -> Result<Box<dyn MutationGuard>, Error> {
        self.inner.try_acquire(admission)
    }

    fn try_acquire_shared(
        &self,
        admission: Arc<RepositoryAdmission>,
    ) -> Result<Box<dyn MutationGuard>, Error> {
        self.inner.try_acquire_shared(admission)
    }

    fn acquire(
        &self,
        admission: Arc<RepositoryAdmission>,
    ) -> Result<Box<dyn MutationGuard>, Error> {
        self.inner.acquire(admission)
    }

    fn acquire_for_transport(
        &self,
        admission: Arc<RepositoryAdmission>,
        operation: &TransportOperation,
    ) -> Result<Box<dyn MutationGuard>, Error> {
        self.note(TRANSPORT)?;
        self.inner.acquire_for_transport(admission, operation)
    }

    fn acquire_for_operation(
        &self,
        admission: Arc<RepositoryAdmission>,
        operation: &MutationOperation,
    ) -> Result<Box<dyn MutationGuard>, Error> {
        self.note(operation.command_name())?;
        self.inner.acquire_for_operation(admission, operation)
    }
}

impl Fixture {
    fn gated(&self, refused: Option<&'static str>) -> (FlowService, Arc<RecordingGate>) {
        let mut jobs = self.jobs();
        let gate = Arc::new(RecordingGate {
            inner: Arc::clone(&jobs.gate),
            refused,
            held: Mutex::new(Vec::new()),
        });
        jobs.gate = gate.clone();
        (self.service_with(Arc::new(self.host(jobs))), gate)
    }
}

async fn run(service: &FlowService, fixture: &Fixture, flow: &str) -> FlowExecution {
    let tag = Some(TAG.to_owned());
    let (_, digest) = service
        .preview_release(&fixture.host(fixture.jobs()), flow.to_owned(), 1, tag.clone())
        .await
        .expect("preview");
    service
        .start_release(
            &fixture.host(fixture.jobs()),
            ReleaseStart {
                flow_id: flow.to_owned(),
                version: 1,
                repository_path: fixture.path(),
                tag_name: tag,
                digest,
                commands: Vec::new(),
            },
        )
        .await
        .expect("release")
}

#[tokio::test]
async fn every_release_change_goes_through_the_mutation_gate() {
    let fixture = Fixture::new().await;
    let (service, gate) = fixture.gated(None);
    let execution = run(&service, &fixture, RELEASE_FLOW_ID).await;
    assert_eq!(execution.state, FlowExecutionState::Completed);
    assert_eq!(gate.count("promote_branch"), 2);
    assert_eq!(gate.count("create_tag"), 1);
    assert_eq!(gate.count(TRANSPORT), 4);
}

#[tokio::test]
async fn a_held_gate_stops_the_release_before_a_branch_moves() {
    let fixture = Fixture::new().await;
    let before = fixture.tip("refs/heads/staging");
    let (service, gate) = fixture.gated(Some("promote_branch"));
    let execution = run(&service, &fixture, RELEASE_FLOW_ID).await;
    assert_eq!(execution.state, FlowExecutionState::Unavailable);
    assert_eq!(gate.count("promote_branch"), 1);
    assert_eq!(fixture.tip("refs/heads/staging"), before);
    assert_eq!(fixture.tip("refs/heads/main"), before);
}

enum PushChange {
    RefuseMain,
    RefuseSecond(AtomicUsize),
    StopAfterUpload(Arc<Notify>),
}

struct ChangedPush {
    inner: LocalReleaseHost,
    push: PushChange,
}

impl ReleaseHost for ChangedPush {
    fn preview(&self, request: ReleasePlanRequest) -> ReleaseFuture<'_, ReleasePreview> {
        self.inner.preview(request)
    }

    fn isolation(&self) -> ReleaseFuture<'_, IsolationClass> {
        self.inner.isolation()
    }

    fn address(&self, remote: String, push: bool) -> ReleaseFuture<'_, ReleaseAddress> {
        self.inner.address(remote, push)
    }

    fn refs(&self, remote: String, names: Vec<String>) -> ReleaseFuture<'_, Vec<ReleaseRefState>> {
        self.inner.refs(remote, names)
    }

    fn push_hook(&self, remote: String) -> ReleaseFuture<'_, Option<ReleasePushHook>> {
        self.inner.push_hook(remote)
    }

    fn fetch(&self, remote: String) -> ReleaseFuture<'_, u32> {
        self.inner.fetch(remote)
    }

    fn promote(&self, request: PromoteBranchRequest) -> ReleaseFuture<'_, PromoteBranchOutcome> {
        self.inner.promote(request)
    }

    fn finish_conflict(
        &self,
        session: BranchIntegrationRequest,
        worktree_path: String,
    ) -> ReleaseFuture<'_, Option<String>> {
        self.inner.finish_conflict(session, worktree_path)
    }

    fn tag(&self, request: TagCreateRequest) -> ReleaseFuture<'_, TagCreateOutcome> {
        self.inner.tag(request)
    }

    fn remove_tag(&self, name: String, object: String) -> ReleaseFuture<'_, ()> {
        self.inner.remove_tag(name, object)
    }

    fn push(&self, request: PushRefspecRequest) -> ReleaseFuture<'_, PushOutcome> {
        match &self.push {
            PushChange::RefuseMain if request.destination_branch == "refs/heads/main" => {
                let remote_name = request.remote_name;
                Box::pin(async { Err(Error::PushRejected { remote_name, rejections: Vec::new() }) })
            }
            PushChange::RefuseMain => self.inner.push(request),
            PushChange::RefuseSecond(calls) if calls.fetch_add(1, Ordering::SeqCst) == 1 => {
                let remote_name = request.remote_name;
                Box::pin(async { Err(Error::PushRejected { remote_name, rejections: Vec::new() }) })
            }
            PushChange::RefuseSecond(_) => self.inner.push(request),
            PushChange::StopAfterUpload(uploaded) => Box::pin(async move {
                self.inner.push(request).await.expect("upload");
                uploaded.notify_one();
                std::future::pending::<Result<PushOutcome, Error>>().await
            }),
        }
    }

    fn run_command<'a>(
        &'a self,
        request: ReleaseCommandRequest,
        progress: &'a dyn FlowProgress,
    ) -> ReleaseFuture<'a, LocalCheckResult> {
        self.inner.run_command(request, progress)
    }
}

#[tokio::test]
async fn a_protected_branch_offers_a_pull_request_from_the_pushed_source() {
    let fixture = Fixture::new().await;
    let next = fixture.tip("refs/heads/dev");
    let before = fixture.remote().refname_to_id("refs/heads/main").expect("main");
    let service = fixture.service_with(Arc::new(ChangedPush {
        inner: fixture.host(fixture.jobs()),
        push: PushChange::RefuseMain,
    }));
    let execution = run(&service, &fixture, RELEASE_FLOW_ID).await;
    assert_eq!(execution.state, FlowExecutionState::Unavailable);
    assert_eq!(
        pull_request_offer(&execution),
        Some(ReleasePullRequestOffer {
            remote: "origin".to_owned(),
            source_branch: "staging".to_owned(),
            target_branch: "main".to_owned(),
        })
    );
    let remote = fixture.remote();
    assert_eq!(remote.refname_to_id("refs/heads/staging").expect("staging"), next);
    assert_eq!(remote.refname_to_id("refs/heads/main").expect("main"), before);
    assert!(remote.refname_to_id("refs/tags/v1.0.0").is_err());
}

#[tokio::test]
async fn a_refused_push_is_not_unknown_and_its_branch_can_be_put_back() {
    let fixture = Fixture::new().await;
    let before = fixture.tip("refs/heads/main");
    let stopped = refused_main(&fixture).await;
    let release = stopped.release.as_deref().expect("release");
    assert!(release.results.iter().any(|result| matches!(
        &result.effect,
        ReleaseEffect::PushUnknown { ref_name, .. } if ref_name == "refs/heads/main"
    )));
    assert!(
        !settled_results(release)
            .iter()
            .any(|result| matches!(result.effect, ReleaseEffect::PushUnknown { .. }))
    );
    fixture
        .service()
        .close_release(stopped.id, stopped.revision, true, &fixture.host(fixture.jobs()))
        .await
        .expect("stop and put back");
    assert_eq!(fixture.tip("refs/heads/main"), before);
    assert!(fixture.repo.refname_to_id("refs/tags/v1.0.0").is_err());
}

fn server_commit(
    remote: &git2::Repository,
    parents: &[git2::Oid],
    files: &[(&str, &str)],
    message: &str,
) -> git2::Oid {
    let signature = signature("Fixture", "fixture@example.test");
    commit_blob_tree(remote, Some("refs/heads/main"), parents, files, message, &signature)
}

async fn refused_main(fixture: &Fixture) -> FlowExecution {
    let service = fixture.service_with(Arc::new(ChangedPush {
        inner: fixture.host(fixture.jobs()),
        push: PushChange::RefuseMain,
    }));
    let stopped = run(&service, fixture, RELEASE_FLOW_ID).await;
    assert_eq!(stopped.state, FlowExecutionState::Unavailable);
    stopped
}

enum ServerMerge {
    MergeCommit,
    Squash,
}

async fn continue_after_the_server_merged(merge: ServerMerge) {
    let fixture = Fixture::new().await;
    let released = fixture.tip("refs/heads/dev");
    let stopped = refused_main(&fixture).await;
    let remote = fixture.remote();
    let main = remote.refname_to_id("refs/heads/main").expect("main");
    let parents = match merge {
        ServerMerge::MergeCommit => vec![main, released],
        ServerMerge::Squash => vec![main],
    };
    let merged =
        server_commit(&remote, &parents, &[("file.txt", "next\n")], "merged on the server");
    let service = fixture.service();
    let (preview, digest) = service
        .preview_remaining(&fixture.host(fixture.jobs()), stopped.id.clone())
        .await
        .expect("rest");
    assert!(preview.blocks.is_empty());
    let replaced = preview
        .notices
        .iter()
        .filter(|notice| matches!(notice.reason, ReleaseRejection::TargetReplaced { .. }))
        .count();
    let finished = service
        .resume_release(
            &fixture.host(fixture.jobs()),
            stopped.id,
            stopped.revision,
            Some(digest),
            Vec::new(),
        )
        .await
        .expect("finish release");
    assert_eq!(finished.state, FlowExecutionState::Completed);
    assert_eq!(remote.refname_to_id("refs/heads/main").expect("main"), merged);
    let tag = remote.refname_to_id("refs/tags/v1.0.0").expect("tag");
    let tagged = remote.find_tag(tag).expect("tag object").target_id();
    match merge {
        ServerMerge::MergeCommit => assert_eq!((replaced, tagged), (0, released)),
        ServerMerge::Squash => assert_eq!((replaced, tagged), (1, merged)),
    }
}

#[tokio::test]
async fn a_merged_pull_request_finishes_the_release_with_the_recorded_tag() {
    continue_after_the_server_merged(ServerMerge::MergeCommit).await;
}

#[tokio::test]
async fn a_squashed_pull_request_tags_the_new_commit_after_a_new_approval() {
    continue_after_the_server_merged(ServerMerge::Squash).await;
}

#[tokio::test]
async fn an_unrelated_commit_on_the_refused_branch_blocks_the_rest() {
    let fixture = Fixture::new().await;
    let released = fixture.tip("refs/heads/dev");
    let stopped = refused_main(&fixture).await;
    let remote = fixture.remote();
    let main = remote.refname_to_id("refs/heads/main").expect("main");
    let files = [("file.txt", "base\n"), ("other.txt", "other\n")];
    let other = server_commit(&remote, &[main], &files, "another pull request");
    let service = fixture.service();
    let (preview, digest) = service
        .preview_remaining(&fixture.host(fixture.jobs()), stopped.id.clone())
        .await
        .expect("rest");
    assert!(preview.notices.is_empty());
    assert!(
        preview
            .blocks
            .iter()
            .any(|block| matches!(block.reason, ReleaseRejection::TargetNotMerged { .. }))
    );
    let refused = service
        .resume_release(
            &fixture.host(fixture.jobs()),
            stopped.id,
            stopped.revision,
            Some(digest),
            Vec::new(),
        )
        .await;
    assert!(matches!(
        refused,
        Err(Error::Release { reason: ReleaseRejection::TargetNotMerged { .. } })
    ));
    assert_eq!(remote.refname_to_id("refs/heads/main").expect("main"), other);
    assert!(remote.refname_to_id("refs/tags/v1.0.0").is_err());
    let tag = fixture.tip("refs/tags/v1.0.0");
    assert_eq!(fixture.repo.find_tag(tag).expect("tag object").target_id(), released);
}

#[tokio::test]
async fn a_release_with_a_refused_push_can_be_stopped() {
    let fixture = Fixture::new().await;
    let stopped = refused_main(&fixture).await;
    let ended = fixture.service().stop(stopped.id, stopped.revision).await.expect("stop");
    assert_eq!(ended.state, FlowExecutionState::Stopped);
}

#[tokio::test]
async fn a_branch_promoted_again_after_its_push_is_pushed_again() {
    let fixture = Fixture::new().await;
    let next = fixture.tip("refs/heads/dev");
    let fix = commit(&fixture.repo, "refs/heads/hotfix", &[next], "file.txt", "fixed\n");
    let mut definition = flows::release_definition();
    definition.id = "twice".to_owned();
    for node in &mut definition.nodes {
        if node.id == "main" {
            node.kind = FlowNodeType::ReleasePush;
            node.settings.release = Some(FlowReleaseSettings::Push { remote: "origin".to_owned() });
        } else if node.id == "tag" {
            node.kind = FlowNodeType::ReleasePromote;
            node.settings.release = Some(FlowReleaseSettings::Promote {
                remote: "origin".to_owned(),
                from: "hotfix".to_owned(),
                to: "staging".to_owned(),
                mode: PromotionMode::FastForwardOnly,
            });
        }
    }
    save(&fixture, &definition).await;
    let service = fixture.service_with(Arc::new(ChangedPush {
        inner: fixture.host(fixture.jobs()),
        push: PushChange::RefuseSecond(AtomicUsize::new(0)),
    }));
    let stopped = run(&service, &fixture, &definition.id).await;
    assert_eq!(stopped.state, FlowExecutionState::Unavailable);
    assert_eq!(fixture.remote().refname_to_id("refs/heads/staging").expect("staging"), next);
    let service = fixture.service();
    let (_, digest) = service
        .preview_remaining(&fixture.host(fixture.jobs()), stopped.id.clone())
        .await
        .expect("rest");
    let finished = service
        .resume_release(
            &fixture.host(fixture.jobs()),
            stopped.id,
            stopped.revision,
            Some(digest),
            Vec::new(),
        )
        .await
        .expect("finish release");
    assert_eq!(finished.state, FlowExecutionState::Completed);
    assert_eq!(fixture.remote().refname_to_id("refs/heads/staging").expect("staging"), fix);
}

fn checked_release(command: &str) -> FlowDefinition {
    let mut definition = flows::release_definition();
    definition.id = "checked".to_owned();
    let node = definition.nodes.iter_mut().find(|node| node.id == "tag").expect("tag node");
    node.kind = FlowNodeType::ReleaseCommand;
    node.settings.release = Some(FlowReleaseSettings::Command {
        branch: "main".to_owned(),
        command: command.to_owned(),
        timeout_secs: 60,
    });
    definition
}

#[tokio::test]
async fn a_command_runs_only_with_the_digest_of_its_current_text() {
    let fixture = Fixture::new().await;
    let common = fixture.repo.commondir().canonicalize().expect("common");
    set_repository_choice(&fixture.store, &common, RepositoryAgentChoice::InMicroVm)
        .expect("choice");
    let definition = checked_release("make check");
    save(&fixture, &definition).await;
    let service = fixture.service();
    let tag = Some(TAG.to_owned());
    let (preview, digest) = service
        .preview_release(&fixture.host(fixture.jobs()), definition.id.clone(), 1, tag.clone())
        .await
        .expect("preview");
    assert!(preview.plan.steps.iter().any(|step| matches!(
        &step.action,
        ReleaseAction::Command { isolation: IsolationClass::MicroVm, .. }
    )));
    let before = fixture.tip("refs/heads/staging");
    for commands in [Vec::new(), vec![command_digest("make release")]] {
        assert!(matches!(
            service
                .start_release(
                    &fixture.host(fixture.jobs()),
                    ReleaseStart {
                        flow_id: definition.id.clone(),
                        version: 1,
                        repository_path: fixture.path(),
                        tag_name: tag.clone(),
                        digest: digest.clone(),
                        commands
                    }
                )
                .await,
            Err(Error::Release { reason: ReleaseRejection::CommandNotApproved { .. } })
        ));
    }
    assert_eq!(fixture.tip("refs/heads/staging"), before);
    let stopped = service
        .start_release(
            &fixture.host(fixture.jobs()),
            ReleaseStart {
                flow_id: definition.id.clone(),
                version: 1,
                repository_path: fixture.path(),
                tag_name: tag,
                digest,
                commands: vec![command_digest("make check")],
            },
        )
        .await
        .expect("release without a microVM");
    assert_eq!(stopped.state, FlowExecutionState::Unavailable);
    assert!(effects(&stopped).iter().all(|(_, effect)| !matches!(
        effect,
        ReleaseEffect::CommandRan { .. } | ReleaseEffect::Pushed { .. }
    )));
}
