use std::path::PathBuf;
use std::sync::Arc;

use git_engine::{CredentialRequest, CredentialSource, GitCredential, StructuralPolicy};
use git_fixtures::{commit_blob_tree, signature};
use shared_errors::{Error, ReleaseRejection};
use shared_types::flow::{FlowDefinition, FlowExecution, FlowExecutionState, FlowNodeType};
use shared_types::release_flow::{FlowReleaseSettings, PromotionMode, ReleaseEffect};
use workspace_runtime::flow_service::FlowService;
use workspace_runtime::flows::{self, RELEASE_FLOW_ID};
use workspace_runtime::release_execution::ReleaseFlowRunner;
use workspace_runtime::release_local::LocalReleaseHost;

const TAG: &str = "v1.0.0";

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
        let host = LocalReleaseHost::new(self.path(), Arc::new(NoCredentials), None);
        FlowService::new(Arc::clone(&self.store), Arc::new(ReleaseFlowRunner::new(Arc::new(host))))
    }

    async fn start(&self, flow: &str) -> Result<FlowExecution, Error> {
        let service = self.service();
        let (_, digest) =
            service.preview_release(flow.to_owned(), 1, self.path(), Some(TAG.to_owned())).await?;
        service.start_release(flow.to_owned(), 1, self.path(), Some(TAG.to_owned()), digest).await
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
        .preview_release(RELEASE_FLOW_ID.to_owned(), 1, fixture.path(), None)
        .await
        .expect("second preview");
    assert!(preview.blocks.is_empty());
    assert!(preview.commits.is_empty());
    let again = fixture
        .service()
        .start_release(RELEASE_FLOW_ID.to_owned(), 1, fixture.path(), None, digest)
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
        .preview_release(RELEASE_FLOW_ID.to_owned(), 1, fixture.path(), Some(TAG.to_owned()))
        .await
        .expect("preview");
    let before = fixture.tip("refs/heads/staging");
    let moved = commit(&fixture.repo, "refs/heads/staging", &[before], "other.txt", "moved\n");
    assert!(matches!(
        service
            .start_release(
                RELEASE_FLOW_ID.to_owned(),
                1,
                fixture.path(),
                Some(TAG.to_owned()),
                digest
            )
            .await,
        Err(Error::Release { reason: ReleaseRejection::PlanChanged })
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
        .preview_release(definition.id.clone(), 1, fixture.path(), Some(TAG.to_owned()))
        .await
        .expect("preview");
    std::fs::rename(fixture.remote_path(), &away).expect("hide remote");
    let failed = service
        .start_release(definition.id.clone(), 1, fixture.path(), Some(TAG.to_owned()), digest)
        .await
        .expect("stopped release");
    assert_eq!(failed.state, FlowExecutionState::Unavailable);
    std::fs::rename(&away, fixture.remote_path()).expect("restore remote");
    drop(service);
    let finished = fixture
        .service()
        .resume_release(failed.id.clone(), failed.revision, None)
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
    let (session, worktree) = effects(&stopped)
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

    let waiting = fixture
        .service()
        .resume_release(stopped.id.clone(), stopped.revision, None)
        .await
        .expect("continue release");
    assert_eq!(waiting.state, FlowExecutionState::Unavailable);
    assert_eq!(promotions(&waiting, "main"), 1);
    let service = fixture.service();
    let (_, digest) = service.preview_remaining(waiting.id.clone()).await.expect("rest");
    let finished = service
        .resume_release(waiting.id.clone(), waiting.revision, Some(digest))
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
