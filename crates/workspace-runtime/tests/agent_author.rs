use git_engine::AdvanceLocalPullRequestHeadOutcome;
use git_engine::CreateLocalPullRequestOutcome;
use git_engine::GitEnvironmentPolicy;
use git_engine::LocalPullRequestId;
use git_fixtures::commit_blobs;
use git2::Oid;
use git2::Repository;
use shared_errors::Error;
use shared_types::agent_runtime::AgentRun;
use shared_types::agent_runtime::AgentRunId;
use shared_types::agent_runtime::IsolationClass;
use shared_types::agent_runtime::RunAttempt;
use shared_types::agent_runtime::RunGroupId;
use shared_types::agent_runtime::RunKind;
use shared_types::agent_runtime::RunState;
use shared_types::agent_runtime::WorktreeDisposition;
use shared_types::agent_runtime::WorktreeId;

use store::AgentRunRecord;
use workspace_runtime::agent_author::AuthorArtifact;
use workspace_runtime::agent_author::AuthorArtifactUnavailableReason;
use workspace_runtime::agent_author::AuthorPublishOutcome;
use workspace_runtime::agent_author::AuthorPublishRefusal;
use workspace_runtime::agent_author::REVISION_AUTHOR_PREFIX;
use workspace_runtime::agent_author::author_artifact;
use workspace_runtime::agent_author::authored_pull_request;
use workspace_runtime::agent_author::commit_author_changes;
use workspace_runtime::agent_author::publish_author_artifact;
use workspace_runtime::agent_author::publish_author_run;

const REPOSITORY: &str = "/repository";
const WORKTREE: &str = "/repository/agent";
const BASE: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const REVISION: &str = "cccccccccccccccccccccccccccccccccccccccc";
const ID: &str = "local-review";

fn record(task_ref: String, state: RunState) -> AgentRunRecord {
    AgentRunRecord {
        worktree_admin_identity: Some("agent-admin".to_owned()),
        ended_at_ms: Some(2),
        ..crate::record_seed::run_record(
            AgentRun {
                worktree_id: Some(WorktreeId::from_bytes([2; 16])),
                worktree_path: Some(WORKTREE.to_owned()),
                state,
                actual_isolation: Some(IsolationClass::MicroVm),
                attempt: RunAttempt::new(1),
                revision: 1,
                disposition: WorktreeDisposition::CleanRemovable,
                updated_at_ms: 2,
                ..crate::record_seed::queued_run(
                    AgentRunId::from_bytes([1; 16]),
                    RunGroupId::new("group".to_owned()).expect("valid group"),
                    REPOSITORY.to_owned(),
                    RunKind::Author,
                    1,
                )
            },
            task_ref,
        )
    }
}

#[test]
fn an_author_run_names_the_pull_request_it_wrote() {
    let new = record(format!("author:{BASE}:Title"), RunState::Completed);
    let revision =
        record(format!("{REVISION_AUTHOR_PREFIX}{ID}:{REVISION}:{BASE}"), RunState::Running);

    assert_eq!(
        authored_pull_request(&new).expect("new task"),
        Some(format!("local-{}", new.run.run_id))
    );
    assert_eq!(authored_pull_request(&revision).expect("revision task"), Some(ID.to_owned()));
}

fn commit(repository: &Repository, parent: Option<Oid>, content: &str) -> Oid {
    commit_blobs(repository, Some("refs/heads/main"), parent, &[("author.txt", content)], content)
}

#[tokio::test]
async fn publishing_author_result_creates_once_and_advances_with_revision() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = directory.path().join("repository");
    let repository = Repository::init(&path).expect("repository");
    let base = commit(&repository, None, "base");
    let head = commit(&repository, Some(base), "head");
    let revised = commit(&repository, Some(head), "revised");
    let repository_path = path.to_str().expect("repository path");
    let sql = store::open_app_sql_store(&directory.path().join("state")).expect("store");
    assert!(matches!(
        publish_author_run(
            repository_path,
            &record(format!("author:{base}:Review"), RunState::Completed),
            &sql,
            GitEnvironmentPolicy::ScrubInherited,
            false,
        )
        .await,
        Err(Error::RepositoryNotInSession { .. })
    ));
    let new = AuthorArtifact::New {
        id: ID.to_owned(),
        title: "Review".to_owned(),
        base_oid: base.to_string(),
        head_oid: head.to_string(),
    };
    let created =
        publish_author_artifact(repository_path, new.clone(), GitEnvironmentPolicy::ScrubInherited)
            .expect("publish new");
    let AuthorPublishOutcome::Published { record } = created else {
        panic!("expected published result");
    };
    let revision = record.revision_oid.as_str().to_owned();
    let repeated =
        publish_author_artifact(repository_path, new.clone(), GitEnvironmentPolicy::ScrubInherited)
            .expect("repeat publish");
    assert!(matches!(repeated, AuthorPublishOutcome::Published { record: repeated }
        if repeated.revision_oid.as_str() == revision));
    let conflicting = AuthorArtifact::New {
        id: ID.to_owned(),
        title: "Review".to_owned(),
        base_oid: base.to_string(),
        head_oid: revised.to_string(),
    };
    assert_eq!(
        publish_author_artifact(repository_path,
            conflicting,
            GitEnvironmentPolicy::ScrubInherited,
        )
        .expect("conflict outcome"),
        AuthorPublishOutcome::Refused { reason: AuthorPublishRefusal::AlreadyExists },
    );
    let revision_artifact = AuthorArtifact::Revision {
        id: ID.to_owned(),
        expected_revision_oid: revision.clone(),
        head_oid: revised.to_string(),
    };
    let advanced = publish_author_artifact(
        repository_path,
        revision_artifact.clone(),
        GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("advance");
    let AuthorPublishOutcome::Published { record: advanced } = advanced else {
        panic!("expected advanced result");
    };
    assert_eq!(advanced.head_oid.as_str(), revised.to_string());
    assert_ne!(advanced.revision_oid.as_str(), revision);
    assert!(matches!(
        publish_author_artifact(repository_path,
            revision_artifact,
            GitEnvironmentPolicy::ScrubInherited,
        )
        .expect("repeat revision"),
        AuthorPublishOutcome::Published { record: repeated }
            if repeated.revision_oid == advanced.revision_oid
    ));
    assert_eq!(
        publish_author_artifact(
            repository_path,
            AuthorArtifact::Revision {
                id: ID.to_owned(),
                expected_revision_oid: revision,
                head_oid: base.to_string(),
            },
            GitEnvironmentPolicy::ScrubInherited,
        )
        .expect("stale revision"),
        AuthorPublishOutcome::Refused { reason: AuthorPublishRefusal::Changed },
    );
}

#[tokio::test]
async fn pruned_author_runs_do_not_adopt_an_unrecorded_pull_request_head() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = directory.path().join("repository");
    let repository = Repository::init(&path).expect("repository");
    let base = commit(&repository, None, "base");
    let head = commit(&repository, Some(base), "head");
    let revised = commit(&repository, Some(head), "revised");
    let repository_path = path.to_str().expect("repository path");
    let sql = store::open_app_sql_store(&directory.path().join("state")).expect("store");
    let mut run = record(format!("author:{base}:Review"), RunState::Completed);
    run.run.repository_id = git_engine::repository_identity(repository_path)
        .expect("repository identity")
        .as_path()
        .to_str()
        .expect("identity path")
        .to_owned();
    run.run.disposition = WorktreeDisposition::Removed;
    run.run.worktree_path = None;
    let id = format!("local-{}", run.run.run_id);
    let created = git_engine::create_local_pull_request(
        repository_path,
        &git_engine::CreateLocalPullRequestRequest {
            id: LocalPullRequestId::parse(&id).expect("id"),
            title: "Review".to_owned(),
            base: base.to_string(),
            head: head.to_string(),
        },
        GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("create matching pull request");
    let CreateLocalPullRequestOutcome::Created(created) = created else {
        panic!("expected created pull request");
    };
    assert_eq!(
        publish_author_run(
            repository_path,
            &run,
            &sql,
            GitEnvironmentPolicy::ScrubInherited,
            false
        )
        .await
        .expect("removed new run"),
        AuthorPublishOutcome::Unavailable {
            reason: AuthorArtifactUnavailableReason::WorktreeMissing,
        },
    );
    let advanced = git_engine::advance_local_pull_request_head(
        repository_path,
        &git_engine::AdvanceLocalPullRequestHeadRequest {
            id: LocalPullRequestId::parse(&id).expect("id"),
            expected_revision_oid: created.revision_oid.clone(),
            head: revised.to_string(),
        },
        GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("advance matching pull request");
    assert!(matches!(advanced, AdvanceLocalPullRequestHeadOutcome::Advanced(_)));
    run.task_ref = format!("local-pr:{id}:{}:{head}", created.revision_oid);
    assert_eq!(
        publish_author_run(
            repository_path,
            &run,
            &sql,
            GitEnvironmentPolicy::ScrubInherited,
            false
        )
        .await
        .expect("removed revision run"),
        AuthorPublishOutcome::Unavailable {
            reason: AuthorArtifactUnavailableReason::WorktreeMissing,
        },
    );
}

#[test]
fn an_unreadable_worktree_is_not_reported_as_changed() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = directory.path().canonicalize().expect("canonical").join("repository");
    let repository = Repository::init(&path).expect("repository");
    let base = commit(&repository, None, "base");
    repository.set_head("refs/heads/main").expect("head");
    let repository_path = path.to_str().expect("repository path");
    let mut run = record(format!("author:{base}:Review"), RunState::Completed);
    let identity = git_engine::create_agent_worktree(
        repository_path,
        run.run.run_id,
        WorktreeId::from_bytes([2; 16]),
    )
    .expect("agent worktree");
    let checkout = Repository::open(&identity.canonical_path).expect("worktree repository");
    std::fs::write(checkout.path().join("index"), "broken").expect("damaged index");
    run.run.repository_id = identity.repository_id;
    run.run.worktree_path = identity.canonical_path.to_str().map(str::to_owned);
    run.worktree_admin_identity = Some(identity.admin_identity);

    let artifact = author_artifact(repository_path, &run).expect("artifact");

    assert_eq!(
        artifact,
        AuthorArtifact::Unavailable { reason: AuthorArtifactUnavailableReason::Unreadable }
    );
}

#[test]
fn a_writing_run_that_left_its_files_uncommitted_ends_as_an_artifact() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = directory.path().canonicalize().expect("canonical").join("repository");
    let repository = Repository::init(&path).expect("repository");
    let base = commit(&repository, None, "base");
    repository.set_head("refs/heads/main").expect("head");
    let repository_path = path.to_str().expect("repository path");
    let mut run = record(format!("author:{base}:Review"), RunState::Completed);
    let identity = git_engine::create_agent_worktree(
        repository_path,
        run.run.run_id,
        WorktreeId::from_bytes([2; 16]),
    )
    .expect("agent worktree");
    run.run.repository_id = identity.repository_id.clone();
    run.run.worktree_path = identity.canonical_path.to_str().map(str::to_owned);
    run.worktree_admin_identity = Some(identity.admin_identity.clone());
    assert_eq!(
        author_artifact(repository_path, &run).expect("artifact"),
        AuthorArtifact::Unavailable { reason: AuthorArtifactUnavailableReason::NoChanges }
    );
    std::fs::write(identity.canonical_path.join("written.txt"), "written").expect("new file");

    let head = commit_author_changes(repository_path, &run).expect("commit").expect("one commit");

    assert!(matches!(
        author_artifact(repository_path, &run).expect("artifact"),
        AuthorArtifact::New { head_oid, .. } if head_oid == head
    ));
}

#[tokio::test]
async fn publishing_commits_leftover_files_unless_they_hold_a_sign_in_token() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = directory.path().canonicalize().expect("canonical").join("repository");
    let repository = Repository::init(&path).expect("repository");
    let base = commit(&repository, None, "base");
    repository.set_head("refs/heads/main").expect("head");
    let repository_path = path.to_str().expect("repository path");
    let sql = store::open_app_sql_store(&directory.path().join("state")).expect("store");
    let mut run = record(format!("author:{base}:Review"), RunState::Completed);
    let identity = git_engine::create_agent_worktree(
        repository_path,
        run.run.run_id,
        WorktreeId::from_bytes([2; 16]),
    )
    .expect("agent worktree");
    run.run.repository_id = identity.repository_id.clone();
    run.run.worktree_path = identity.canonical_path.to_str().map(str::to_owned);
    run.worktree_admin_identity = Some(identity.admin_identity.clone());
    let written = identity.canonical_path.join("written.txt");
    std::fs::write(&written, format!("token ya29.{}", "A1".repeat(20))).expect("token file");

    assert_eq!(
        publish_author_run(
            repository_path,
            &run,
            &sql,
            GitEnvironmentPolicy::ScrubInherited,
            false
        )
        .await
        .expect("refused publish"),
        AuthorPublishOutcome::Unavailable { reason: AuthorArtifactUnavailableReason::SignInToken },
    );
    std::fs::write(&written, "written").expect("clean file");

    assert!(matches!(
        publish_author_run(
            repository_path,
            &run,
            &sql,
            GitEnvironmentPolicy::ScrubInherited,
            false
        )
        .await
        .expect("publish"),
        AuthorPublishOutcome::Published { .. }
    ));
}

struct AgentCommits {
    _directory: tempfile::TempDir,
    repository: Repository,
    repository_path: String,
    sql: store::SqlStore,
    run: AgentRunRecord,
    linked: Repository,
    base: Oid,
    tree: Oid,
    time: git2::Time,
}

fn agent_commits() -> AgentCommits {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = directory.path().canonicalize().expect("canonical").join("repository");
    let repository = Repository::init(&path).expect("repository");
    let mut config = repository.config().expect("config");
    config.set_str("user.name", "Person").expect("name");
    config.set_str("user.email", "person@example.test").expect("email");
    config.set_bool("commit.gpgsign", false).expect("unsigned");
    let base = commit(&repository, None, "base");
    repository.set_head("refs/heads/main").expect("head");
    let repository_path = path.to_str().expect("repository path").to_owned();
    let sql = store::open_app_sql_store(&directory.path().join("state")).expect("store");
    let mut run = record(format!("author:{base}:Review"), RunState::Completed);
    run.run.created_at_ms = 0;
    let identity = git_engine::create_agent_worktree(
        &repository_path,
        run.run.run_id,
        WorktreeId::from_bytes([2; 16]),
    )
    .expect("agent worktree");
    run.run.repository_id = identity.repository_id.clone();
    run.run.worktree_path = identity.canonical_path.to_str().map(str::to_owned);
    run.worktree_admin_identity = Some(identity.admin_identity.clone());
    let linked = Repository::open(&identity.canonical_path).expect("linked");
    linked.set_head_detached(base).expect("detach");
    let base_tree = linked.find_commit(base).expect("base").tree().expect("tree");
    let mut entries = linked.treebuilder(Some(&base_tree)).expect("entries");
    let blob = linked.blob(b"written").expect("blob");
    entries.insert("written.txt", blob, 0o100_644).expect("entry");
    let tree = linked.find_tree(entries.write().expect("write")).expect("tree");
    let time = git2::Time::new(1_000, 60);
    let by = |name: &str, email: &str| git2::Signature::new(name, email, &time).expect("signature");
    let agent = by("GitVane Agent", "gitvane-agent@localhost");
    let other = by("Other", "other@example.test");
    let mut head = base;
    for (who, message) in [(&agent, "first\n"), (&other, "foreign\n"), (&agent, "last\n")] {
        let parent = linked.find_commit(head).expect("parent");
        head = linked
            .commit(Some("HEAD"), who, who, message, &tree, &[&parent])
            .expect("agent commit");
    }
    let mut checkout = git2::build::CheckoutBuilder::new();
    linked.checkout_head(Some(checkout.force())).expect("checkout");

    let tree_id = tree.id();
    drop((base_tree, entries, config, tree));
    AgentCommits {
        _directory: directory,
        repository,
        repository_path,
        sql,
        run,
        linked,
        base,
        tree: tree_id,
        time,
    }
}

#[tokio::test]
async fn published_agent_commits_carry_the_identity_of_the_person() {
    let AgentCommits {
        _directory,
        repository,
        repository_path,
        sql,
        run,
        linked,
        base,
        tree,
        time,
    } = agent_commits();
    let publish = || {
        publish_author_run(
            &repository_path,
            &run,
            &sql,
            GitEnvironmentPolicy::ScrubInherited,
            false,
        )
    };
    assert!(matches!(publish().await.expect("publish"), AuthorPublishOutcome::Published { .. }));
    let tip = linked.head().expect("head").target().expect("tip");
    assert!(matches!(publish().await.expect("again"), AuthorPublishOutcome::Published { .. }));
    assert_eq!(linked.head().expect("head").target(), Some(tip));

    let mut walk = repository.revwalk().expect("walk");
    walk.push(tip).expect("tip");
    walk.hide(base).expect("base");
    let written: Vec<_> =
        walk.map(|oid| repository.find_commit(oid.expect("oid")).expect("commit")).collect();
    let messages: Vec<_> = written.iter().map(|commit| commit.message().expect("text")).collect();
    assert_eq!(messages, ["last\n", "foreign\n", "first\n"]);
    let authors: Vec<_> =
        written.iter().map(|commit| commit.author().email().expect("email").to_owned()).collect();
    assert_eq!(authors, ["person@example.test", "other@example.test", "person@example.test"]);
    assert_eq!(written[0].committer().email().expect("email"), "person@example.test");
    assert_eq!(written[1].committer().email().expect("email"), "other@example.test");
    assert_eq!(written[2].author().when(), time);
    assert_eq!(written[2].tree_id(), tree);
}

#[tokio::test]
async fn an_earlier_publication_under_the_agent_is_replaced_only_when_confirmed() {
    let AgentCommits { _directory, repository, repository_path, sql, run, .. } = agent_commits();
    let policy = GitEnvironmentPolicy::ScrubInherited;
    let earlier = author_artifact(&repository_path, &run).expect("artifact");
    publish_author_artifact(&repository_path, earlier, policy).expect("earlier publication");
    let id = LocalPullRequestId::parse(&format!("local-{}", run.run.run_id)).expect("id");
    let published = || match git_engine::open_local_pull_request(&repository_path, &id) {
        Ok(git_engine::OpenLocalPullRequestOutcome::Found(found)) => {
            let head = Oid::from_str(&found.head_oid).expect("head");
            let commit = repository.find_commit(head).expect("commit");
            commit.author().email().expect("email").to_owned()
        }
        other => panic!("no pull request: {other:?}"),
    };

    let refused = publish_author_run(&repository_path, &run, &sql, policy, false).await;
    assert_eq!(
        refused.expect("asked"),
        AuthorPublishOutcome::Refused { reason: AuthorPublishRefusal::EarlierIdentity },
    );
    assert_eq!(published(), "gitvane-agent@localhost");

    let replaced = publish_author_run(&repository_path, &run, &sql, policy, true).await;
    assert!(matches!(replaced.expect("replaced"), AuthorPublishOutcome::Published { .. }));
    assert_eq!(published(), "person@example.test");
}
