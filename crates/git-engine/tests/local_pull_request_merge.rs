use crate::common;

use std::fs;
use std::path::PathBuf;
use std::process::Command;

use git_engine::{
    CreateLocalPullRequestOutcome, CreateLocalPullRequestRequest, CreateLocalReviewThreadRequest,
    LOCAL_PULL_REQUEST_REF_PREFIX, LocalCheckVerdict, LocalMergeGate, LocalMergeRefusal,
    LocalMergeStrategy, LocalPullRequestId, LocalReviewAuthor, LocalReviewThreadMutationOutcome,
    MergeLocalPullRequestOutcome, MergeLocalPullRequestRequest, OpenLocalPullRequestOutcome,
    SetLocalReviewThreadResolutionRequest, create_local_pull_request, create_local_review_thread,
    merge_local_pull_request, merge_local_pull_request_on_target,
    merge_local_pull_request_on_target_with_rendezvous, merge_local_pull_request_with_rendezvous,
    open_local_pull_request, set_local_review_thread_resolution,
    unresolved_local_review_thread_count,
};
use git2::{Oid, Repository, Signature, Time, WorktreeAddOptions};
use shared_errors::{Error, FlowRejection};
use shared_types::DiffSide;
use tempfile::TempDir;

const BASE_REF: &str = "refs/heads/main";
const HEAD_REF: &str = "refs/heads/review";
const ROOT_REF: &str = "refs/heads/root";
const FILE_NAME: &str = "fixture.txt";
const STRUCTURAL_FILE_NAME: &str = "sample.rs";
const STRUCTURAL_CORPUS: &str = "tests/fixtures/stack_restack_source/rs_adjacent_functions";
const MANIFEST_NAME: &str = "manifest.json";
const FILE_MODE: i32 = 0o100644;
const ID: &str = "merge-review";
const TITLE: &str = "Merge review";
const SQUASH_MESSAGE: &str = "Squashed local review";
const CHECK_NAME: &str = "unit-tests";
const WORKTREE_NAME: &str = "target-worktree";
const ROOT_CONTENT: &str = "root\n";
const BASE_CONTENT: &str = "base\n";
const FIRST_CONTENT: &str = "first review commit\n";
const SECOND_CONTENT: &str = "second review commit\n";
const CONFLICT_CONTENT: &str = "conflicting review commit\n";
const DIRTY_CONTENT: &str = "dirty\n";
const THREAD_ID: &str = "merge-thread";
const COMMENT_ID: &str = "merge-comment";
const COMMENT_BODY: &str = "preserve this review thread";
const USER_NAME: &str = "Desktop User";
const USER_EMAIL: &str = "desktop@example.test";
const HOOK_FILE: &str = "prepare-commit-msg";
const HOOK_SCRIPT: &str = "#!/bin/sh\nexit 1\n";
const IDENTITY_OVERRIDE_CHILD: &str = "GITVANE_LOCAL_MERGE_IDENTITY_OVERRIDE_CHILD";
const OVERRIDE_AUTHOR_NAME: &str = "Environment Author";
const OVERRIDE_AUTHOR_EMAIL: &str = "author@example.test";
const OVERRIDE_COMMITTER_NAME: &str = "Environment Committer";
const OVERRIDE_COMMITTER_EMAIL: &str = "committer@example.test";
const OVERRIDE_DATE: &str = "2009-02-13T23:31:30 +0000";
const OVERRIDE_TIMESTAMP: i64 = 1_234_567_890;
const WORKTREE_USER_NAME: &str = "Target Worktree User";
const WORKTREE_USER_EMAIL: &str = "target-worktree@example.test";
const WORKTREE_HOOK_SCRIPT: &str = "#!/bin/sh\nprintf 'ran\\n' >> \"$GITVANE_HOOK_MARKER\"\n";
const HOOK_MARKER_ENV: &str = "GITVANE_HOOK_MARKER";
const WORKTREE_HOOK_CHILD: &str = "GITVANE_LOCAL_MERGE_WORKTREE_HOOK_CHILD";
const RELATIVE_WORKTREE_HOOKS: &str = "../target-hooks";
const STOCK_MERGE_MESSAGE: &str = "Stock worktree merge";
const SECOND_PR_ID: &str = "second-task";
const THIRD_PR_ID: &str = "third-task";
const SECOND_FILE_NAME: &str = "second.txt";
const THIRD_FILE_NAME: &str = "third.txt";
const SECOND_TASK_CONTENT: &str = "second task\n";
const THIRD_TASK_CONTENT: &str = "third task\n";
const SHORT_BASE_BRANCH: &str = "main";
const MISSING_TARGET: &str = "origin/missing";
const MISSING_TARGET_REF: &str = "refs/heads/origin/missing";
const REMOTE_TARGET_REF: &str = "refs/remotes/origin/missing";
const TAG_TARGET_REF: &str = "refs/tags/origin/missing";
const SYMBOLIC_TARGET: &str = "symbolic-target";
const SYMBOLIC_TARGET_REF: &str = "refs/heads/symbolic-target";
const INVALID_TARGET_FLOOR: usize = 10;
const WORKTREE_POPULATION_FLOOR: usize = 1;

struct Fixture {
    _directory: TempDir,
    repository: Repository,
    path: PathBuf,
    root: Oid,
    base: Oid,
    head: Oid,
}

impl Fixture {
    fn linear() -> Self {
        Self::new(false)
    }

    fn conflicting() -> Self {
        Self::new(true)
    }

    fn structural() -> Self {
        let directory = tempfile::tempdir().expect("fixture directory");
        let path = directory.path().join("repository");
        let repository = Repository::init(&path).expect("repository");
        configure_user(&repository);
        let source = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(STRUCTURAL_CORPUS);
        let content = |side: &str| {
            fs::read_to_string(source.join(format!("{side}.rs"))).expect("structural corpus")
        };
        let root = commit_named(
            &repository,
            Some(ROOT_REF),
            &[],
            STRUCTURAL_FILE_NAME,
            &content("base"),
            "root",
        );
        let base = commit_named(
            &repository,
            Some(BASE_REF),
            &[root],
            STRUCTURAL_FILE_NAME,
            &content("ours"),
            "base",
        );
        let head = commit_named(
            &repository,
            Some(HEAD_REF),
            &[root],
            STRUCTURAL_FILE_NAME,
            &content("theirs"),
            "review",
        );
        repository.set_head(HEAD_REF).expect("head");
        let fixture = Self { _directory: directory, repository, path, root, base, head };
        fixture.create_pull_request();
        fixture
    }

    fn new(conflicting: bool) -> Self {
        let directory = tempfile::tempdir().expect("fixture directory");
        let path = directory.path().join("repository");
        let repository = Repository::init(&path).expect("repository");
        configure_user(&repository);
        let root = commit(&repository, Some(ROOT_REF), &[], ROOT_CONTENT, "root");
        let base = commit(&repository, Some(BASE_REF), &[root], BASE_CONTENT, "base");
        let head_parent = if conflicting { root } else { base };
        let first = commit(
            &repository,
            Some(HEAD_REF),
            &[head_parent],
            if conflicting { CONFLICT_CONTENT } else { FIRST_CONTENT },
            "review one",
        );
        let head = commit(
            &repository,
            Some(HEAD_REF),
            &[first],
            if conflicting { CONFLICT_CONTENT } else { SECOND_CONTENT },
            "review two",
        );
        repository.set_head(HEAD_REF).expect("head");
        let fixture = Self { _directory: directory, repository, path, root, base, head };
        fixture.create_pull_request();
        fixture
    }

    fn path(&self) -> &str {
        self.path.to_str().expect("utf8 fixture path")
    }

    fn id(&self) -> LocalPullRequestId {
        LocalPullRequestId::parse(ID).expect("canonical id")
    }

    fn create_pull_request(&self) {
        let request = CreateLocalPullRequestRequest {
            id: self.id(),
            title: TITLE.to_owned(),
            base: self.base.to_string(),
            head: self.head.to_string(),
        };
        let outcome = create_local_pull_request(
            self.path(),
            &request,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
        .expect("create local pr");
        assert!(matches!(outcome, CreateLocalPullRequestOutcome::Created(_)));
    }

    fn independent_pull_request(
        &self,
        id: &str,
        file_name: &str,
        content: &str,
    ) -> MergeLocalPullRequestRequest {
        let parent = self.repository.find_commit(self.base).expect("task base");
        let parent_tree = parent.tree().expect("base tree");
        let blob = self.repository.blob(content.as_bytes()).expect("task blob");
        let mut builder = self.repository.treebuilder(Some(&parent_tree)).expect("task tree");
        builder.insert(file_name, blob, FILE_MODE).expect("task file");
        let tree_oid = builder.write().expect("write task tree");
        let tree = self.repository.find_tree(tree_oid).expect("task tree");
        let head = self
            .repository
            .commit(None, &signature(), &signature(), id, &tree, &[&parent])
            .expect("task commit");
        let pull_request_id = LocalPullRequestId::parse(id).expect("task id");
        let request = CreateLocalPullRequestRequest {
            id: pull_request_id.clone(),
            title: id.to_owned(),
            base: self.base.to_string(),
            head: head.to_string(),
        };
        assert!(matches!(
            create_local_pull_request(
                self.path(),
                &request,
                git_engine::GitEnvironmentPolicy::ScrubInherited,
            )
            .expect("task pull request"),
            CreateLocalPullRequestOutcome::Created(_)
        ));
        MergeLocalPullRequestRequest {
            id: pull_request_id,
            strategy: LocalMergeStrategy::Merge,
            expected_head_oid: head.to_string(),
            expected_base_oid: self.base.to_string(),
            target_branch: BASE_REF.to_owned(),
            squash_message: None,
        }
    }

    fn request(&self, strategy: LocalMergeStrategy) -> MergeLocalPullRequestRequest {
        MergeLocalPullRequestRequest {
            id: self.id(),
            strategy,
            expected_head_oid: self.head.to_string(),
            expected_base_oid: self.base.to_string(),
            target_branch: BASE_REF.to_owned(),
            squash_message: None,
        }
    }

    fn revision_oid(&self) -> String {
        match open_local_pull_request(self.path(), &self.id()).expect("open local pr") {
            OpenLocalPullRequestOutcome::Found(record) => record.revision_oid,
            outcome => panic!("unexpected open outcome: {outcome:?}"),
        }
    }

    fn target_oid(&self) -> Oid {
        self.repository.refname_to_id(BASE_REF).expect("target oid")
    }

    fn linked_target_worktree(&self) -> PathBuf {
        let path = self._directory.path().join(WORKTREE_NAME);
        let reference = self.repository.find_reference(BASE_REF).expect("target ref");
        let mut options = WorktreeAddOptions::new();
        options.reference(Some(&reference));
        self.repository.worktree(WORKTREE_NAME, &path, Some(&options)).expect("linked worktree");
        path
    }
}

fn signature() -> Signature<'static> {
    Signature::new("Fixture", "fixture@example.test", &Time::new(1, 0)).expect("signature")
}

fn configure_user(repository: &Repository) {
    let mut config = repository.config().expect("config");
    config.set_str("user.name", USER_NAME).expect("user name");
    config.set_str("user.email", USER_EMAIL).expect("user email");
}

fn commit(
    repository: &Repository,
    reference: Option<&str>,
    parents: &[Oid],
    content: &str,
    message: &str,
) -> Oid {
    commit_named(repository, reference, parents, FILE_NAME, content, message)
}

fn commit_named(
    repository: &Repository,
    reference: Option<&str>,
    parents: &[Oid],
    path: &str,
    content: &str,
    message: &str,
) -> Oid {
    let blob = repository.blob(content.as_bytes()).expect("blob");
    let mut builder = repository.treebuilder(None).expect("tree builder");
    builder.insert(path, blob, FILE_MODE).expect("tree entry");
    let tree_oid = builder.write().expect("tree");
    let tree = repository.find_tree(tree_oid).expect("find tree");
    let parent_commits =
        parents.iter().map(|oid| repository.find_commit(*oid).expect("parent")).collect::<Vec<_>>();
    let parent_refs = parent_commits.iter().collect::<Vec<_>>();
    let signature = signature();
    repository
        .commit(reference, &signature, &signature, message, &tree, &parent_refs)
        .expect("commit")
}

#[test]
fn desktop_merge_resolves_independent_functions_only_when_enabled() {
    let fixture = Fixture::structural();
    let before_index = fixture.repository.index().expect("index").write_tree().expect("tree");
    let expected = fs::read(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(STRUCTURAL_CORPUS).join("expected.rs"),
    )
    .expect("expected merge");
    let oid = merged_oid(
        merge_local_pull_request(
            fixture.path(),
            &fixture.request(LocalMergeStrategy::Merge),
            &green_gate(),
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            git_engine::StructuralPolicy::Enabled,
        )
        .expect("desktop merge"),
    );
    let commit = fixture.repository.find_commit(oid).expect("merged commit");
    let tree = commit.tree().expect("merged tree");
    let entry = tree.get_name(STRUCTURAL_FILE_NAME).expect("merged path");
    let blob = fixture.repository.find_blob(entry.id()).expect("merged blob");
    assert_eq!(blob.content(), expected);
    assert_eq!(
        fixture.repository.index().expect("index").write_tree().expect("tree"),
        before_index
    );
    assert!(!fixture.path.join(STRUCTURAL_FILE_NAME).exists());

    let disabled = Fixture::structural();
    let target = disabled.target_oid();
    let reason = refused(
        merge_local_pull_request(
            disabled.path(),
            &disabled.request(LocalMergeStrategy::Merge),
            &green_gate(),
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            git_engine::StructuralPolicy::Disabled,
        )
        .expect("stock conflict"),
    );
    assert!(matches!(reason, LocalMergeRefusal::Conflicts { .. }));
    assert_eq!(disabled.target_oid(), target);
}

#[test]
fn structurally_resolved_desktop_merge_uses_repository_user_identity() {
    let fixture = Fixture::structural();
    let mut config = fixture.repository.config().expect("config");
    config.set_str("user.name", USER_NAME).expect("user name");
    config.set_str("user.email", USER_EMAIL).expect("user email");
    let oid = merged_oid(
        merge_local_pull_request(
            fixture.path(),
            &fixture.request(LocalMergeStrategy::Merge),
            &green_gate(),
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            git_engine::StructuralPolicy::Enabled,
        )
        .expect("structural desktop merge"),
    );
    let commit = fixture.repository.find_commit(oid).expect("merge commit");
    assert_eq!(commit.author().name().expect("author name"), USER_NAME);
    assert_eq!(commit.author().email().expect("author email"), USER_EMAIL);
    assert_eq!(commit.committer().name().expect("committer name"), USER_NAME);
    assert_eq!(commit.committer().email().expect("committer email"), USER_EMAIL);
}

#[test]
fn desktop_merges_ignore_daemon_identity_and_dates() {
    if std::env::var_os(IDENTITY_OVERRIDE_CHILD).is_some() {
        for (fixture, strategy) in [
            (Fixture::structural(), LocalMergeStrategy::Merge),
            (Fixture::linear(), LocalMergeStrategy::Squash),
        ] {
            let oid = merged_oid(
                merge_local_pull_request(
                    fixture.path(),
                    &fixture.request(strategy),
                    &green_gate(),
                    git_engine::GitEnvironmentPolicy::ScrubInherited,
                    git_engine::StructuralPolicy::Enabled,
                )
                .expect("desktop merge"),
            );
            let commit = fixture.repository.find_commit(oid).expect("merge commit");
            assert_eq!(commit.author().name().expect("author name"), USER_NAME);
            assert_eq!(commit.author().email().expect("author email"), USER_EMAIL);
            assert_eq!(commit.committer().name().expect("committer name"), USER_NAME);
            assert_eq!(commit.committer().email().expect("committer email"), USER_EMAIL);
            assert_ne!(commit.author().when().seconds(), OVERRIDE_TIMESTAMP);
            assert_ne!(commit.committer().when().seconds(), OVERRIDE_TIMESTAMP);
        }
        return;
    }

    let output = Command::new(std::env::current_exe().expect("test executable"))
        .args([
            "--exact",
            "local_pull_request_merge::desktop_merges_ignore_daemon_identity_and_dates",
        ])
        .env(IDENTITY_OVERRIDE_CHILD, "1")
        .env("GIT_AUTHOR_NAME", OVERRIDE_AUTHOR_NAME)
        .env("GIT_AUTHOR_EMAIL", OVERRIDE_AUTHOR_EMAIL)
        .env("GIT_COMMITTER_NAME", OVERRIDE_COMMITTER_NAME)
        .env("GIT_COMMITTER_EMAIL", OVERRIDE_COMMITTER_EMAIL)
        .env("GIT_AUTHOR_DATE", OVERRIDE_DATE)
        .env("GIT_COMMITTER_DATE", OVERRIDE_DATE)
        .output()
        .expect("merge test child");
    assert!(
        output.status.success(),
        "merge test child failed: {}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[cfg(unix)]
#[test]
fn structurally_resolved_desktop_merge_respects_rejecting_commit_hook() {
    let fixture = Fixture::structural();
    let hooks = fixture._directory.path().join("hooks");
    fs::create_dir(&hooks).expect("hooks directory");
    let hook = hooks.join(HOOK_FILE);
    common::script_fixture::write_executable(&hook, HOOK_SCRIPT);
    fixture
        .repository
        .config()
        .expect("config")
        .set_str("core.hooksPath", hooks.to_str().expect("hooks path"))
        .expect("hooks configuration");
    let target = fixture.target_oid();
    let revision = fixture.revision_oid();
    let result = merge_local_pull_request(
        fixture.path(),
        &fixture.request(LocalMergeStrategy::Merge),
        &green_gate(),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    );
    assert!(result.is_err(), "rejecting hook must stop the merge: {result:?}");
    assert_unchanged(&fixture, target, &revision);
}

#[cfg(unix)]
#[test]
fn desktop_merge_uses_target_worktree_identity_and_hooks() {
    if std::env::var_os(WORKTREE_HOOK_CHILD).is_none() {
        let output = Command::new(std::env::current_exe().expect("test executable"))
            .args([
                "--exact",
                "local_pull_request_merge::desktop_merge_uses_target_worktree_identity_and_hooks",
            ])
            .env(WORKTREE_HOOK_CHILD, "1")
            .env_remove(HOOK_MARKER_ENV)
            .env_remove("GIT_AUTHOR_NAME")
            .env_remove("GIT_AUTHOR_EMAIL")
            .env_remove("GIT_COMMITTER_NAME")
            .env_remove("GIT_COMMITTER_EMAIL")
            .output()
            .expect("merge test child");
        assert!(
            output.status.success(),
            "merge test child failed: {}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }

    let fixture = Fixture::linear();
    let (_, marker) = configured_target_worktree(&fixture);
    unsafe { std::env::set_var(HOOK_MARKER_ENV, &marker) };
    let oid = merged_oid(
        merge_local_pull_request(
            fixture.path(),
            &fixture.request(LocalMergeStrategy::Merge),
            &green_gate(),
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            git_engine::StructuralPolicy::Enabled,
        )
        .expect("desktop merge"),
    );
    let commit = fixture.repository.find_commit(oid).expect("merge commit");
    assert_eq!(commit.author().name().expect("author name"), WORKTREE_USER_NAME);
    assert_eq!(commit.author().email().expect("author email"), WORKTREE_USER_EMAIL);
    assert_eq!(commit.committer().name().expect("committer name"), WORKTREE_USER_NAME);
    assert_eq!(commit.committer().email().expect("committer email"), WORKTREE_USER_EMAIL);
    assert_eq!(fs::read_to_string(&marker).expect("target hook marker"), "ran\n");

    let stock = Fixture::linear();
    let (stock_target, stock_marker) = configured_target_worktree(&stock);
    unsafe { std::env::set_var(HOOK_MARKER_ENV, &stock_marker) };
    let output = Command::new("git")
        .arg("-C")
        .arg(&stock_target)
        .args(["merge", "--no-ff", "-m", STOCK_MERGE_MESSAGE, "review"])
        .output()
        .expect("stock merge command");
    assert!(
        output.status.success(),
        "stock merge failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stock_oid = stock.repository.refname_to_id(BASE_REF).expect("stock merge oid");
    let stock_commit = stock.repository.find_commit(stock_oid).expect("stock merge commit");
    assert_eq!(
        commit.author().name().expect("desktop author name"),
        stock_commit.author().name().expect("stock author name")
    );
    assert_eq!(
        commit.author().email().expect("desktop author email"),
        stock_commit.author().email().expect("stock author email")
    );
    assert_eq!(
        commit.committer().name().expect("desktop committer name"),
        stock_commit.committer().name().expect("stock committer name")
    );
    assert_eq!(
        commit.committer().email().expect("desktop committer email"),
        stock_commit.committer().email().expect("stock committer email")
    );
    assert_eq!(fs::read_to_string(&stock_marker).expect("stock hook marker"), "ran\n");
}

#[cfg(unix)]
fn configured_target_worktree(fixture: &Fixture) -> (PathBuf, PathBuf) {
    use std::os::unix::fs::PermissionsExt;

    let target = fixture.linked_target_worktree();
    let hooks = fixture._directory.path().join("target-hooks");
    let marker = fixture._directory.path().join("target-hook-marker");
    fs::create_dir(&hooks).expect("hooks directory");
    let hook = hooks.join(HOOK_FILE);
    fs::write(&hook, WORKTREE_HOOK_SCRIPT).expect("hook script");
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).expect("executable hook");
    fixture
        .repository
        .config()
        .expect("config")
        .set_bool("extensions.worktreeConfig", true)
        .expect("worktree configuration extension");
    for (key, value) in [
        ("user.name", WORKTREE_USER_NAME),
        ("user.email", WORKTREE_USER_EMAIL),
        ("core.hooksPath", RELATIVE_WORKTREE_HOOKS),
    ] {
        let output = Command::new("git")
            .arg("-C")
            .arg(&target)
            .args(["config", "--worktree", key, value])
            .output()
            .expect("worktree config command");
        assert!(
            output.status.success(),
            "worktree config failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let output = Command::new("git")
        .arg("-C")
        .arg(&target)
        .args(["config", "--worktree", "--get", "user.name"])
        .output()
        .expect("read worktree identity");
    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), WORKTREE_USER_NAME);
    (target, marker)
}

#[test]
fn desktop_merge_refuses_remaining_conflicts_when_enabled() {
    let fixture = Fixture::conflicting();
    let target = fixture.target_oid();
    let reason = refused(
        merge_local_pull_request(
            fixture.path(),
            &fixture.request(LocalMergeStrategy::Merge),
            &green_gate(),
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            git_engine::StructuralPolicy::Enabled,
        )
        .expect("remaining conflict"),
    );
    assert!(matches!(reason, LocalMergeRefusal::Conflicts { .. }));
    assert_eq!(fixture.target_oid(), target);
}

fn green_gate() -> LocalMergeGate {
    LocalMergeGate { checks: LocalCheckVerdict::Green, unresolved_threads: 0 }
}

fn assert_unchanged(fixture: &Fixture, target: Oid, revision: &str) {
    assert_eq!(fixture.target_oid(), target);
    assert_eq!(fixture.revision_oid(), revision);
}

fn refused(outcome: MergeLocalPullRequestOutcome) -> LocalMergeRefusal {
    match outcome {
        MergeLocalPullRequestOutcome::Refused(reason) => reason,
        outcome => panic!("unexpected merge outcome: {outcome:?}"),
    }
}

fn merged_oid(outcome: MergeLocalPullRequestOutcome) -> Oid {
    match outcome {
        MergeLocalPullRequestOutcome::Merged { merge_oid, target_branch } => {
            assert_eq!(target_branch, BASE_REF);
            Oid::from_str(&merge_oid).expect("merge oid")
        }
        outcome => panic!("unexpected merge outcome: {outcome:?}"),
    }
}

#[test]
fn short_target_merges_a_non_checked_out_local_branch() -> Result<(), Box<dyn std::error::Error>> {
    let fixture = Fixture::linear();
    let worktrees = git_engine::list_worktrees(fixture.path())?;
    assert!(worktrees.len() >= WORKTREE_POPULATION_FLOOR);
    assert!(worktrees.iter().all(|tree| tree.branch_name.as_deref() != Some(SHORT_BASE_BRANCH)));
    let mut request = fixture.request(LocalMergeStrategy::Merge);
    request.target_branch = SHORT_BASE_BRANCH.to_owned();
    let oid = merged_oid(merge_local_pull_request_on_target(
        fixture.path(),
        &request,
        &fixture.base.to_string(),
        &green_gate(),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Disabled,
    )?);
    assert_eq!(fixture.target_oid(), oid);
    assert_eq!(fixture.repository.head()?.name()?, HEAD_REF);
    assert_eq!(fixture.repository.refname_to_id(HEAD_REF)?, fixture.head);
    let OpenLocalPullRequestOutcome::Found(record) =
        open_local_pull_request(fixture.path(), &fixture.id())?
    else {
        return Err("merged local PR is missing".into());
    };
    assert_eq!(record.state, git_engine::LocalPullRequestState::Merged);
    assert_eq!(record.merge_oid, Some(oid.to_string()));
    Ok(())
}

#[test]
fn short_target_merges_a_clean_linked_worktree_branch() -> Result<(), Box<dyn std::error::Error>> {
    let fixture = Fixture::linear();
    let worktree = fixture.linked_target_worktree();
    let contents = fs::read(worktree.join(FILE_NAME))?;
    let mut request = fixture.request(LocalMergeStrategy::Merge);
    request.target_branch = SHORT_BASE_BRANCH.to_owned();
    let oid = merged_oid(merge_local_pull_request(
        fixture.path(),
        &request,
        &green_gate(),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Disabled,
    )?);
    assert_eq!(fixture.target_oid(), oid);
    assert_eq!(fs::read(worktree.join(FILE_NAME))?, contents);
    Ok(())
}

#[test]
fn short_target_preserves_dirty_linked_worktree_refusal() -> Result<(), Box<dyn std::error::Error>>
{
    let fixture = Fixture::linear();
    let worktree = fixture.linked_target_worktree();
    fs::write(worktree.join(FILE_NAME), DIRTY_CONTENT)?;
    let revision = fixture.revision_oid();
    let mut request = fixture.request(LocalMergeStrategy::Merge);
    request.target_branch = SHORT_BASE_BRANCH.to_owned();
    let reason = refused(merge_local_pull_request(
        fixture.path(),
        &request,
        &green_gate(),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Disabled,
    )?);
    assert!(matches!(reason, LocalMergeRefusal::DirtyTargetWorktree { .. }));
    assert_unchanged(&fixture, fixture.base, &revision);
    assert_eq!(fs::read_to_string(worktree.join(FILE_NAME))?, DIRTY_CONTENT);
    Ok(())
}

#[test]
fn short_target_with_a_missing_gitdir_pointer_fails_closed()
-> Result<(), Box<dyn std::error::Error>> {
    let fixture = Fixture::linear();
    let worktree = fixture.linked_target_worktree();
    fs::rename(worktree.join(".git"), worktree.join(".git.moved"))?;
    assert!(worktree.is_dir());
    let before = fixture.target_oid();
    let mut request = fixture.request(LocalMergeStrategy::Merge);
    request.target_branch = SHORT_BASE_BRANCH.to_owned();
    let outcome = merge_local_pull_request(
        fixture.path(),
        &request,
        &green_gate(),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Disabled,
    );
    assert!(outcome.is_err());
    assert_eq!(fixture.target_oid(), before);
    Ok(())
}

#[test]
fn short_target_preserves_moved_branch_refusal() -> Result<(), Box<dyn std::error::Error>> {
    let fixture = Fixture::linear();
    fixture.repository.reference(BASE_REF, fixture.root, true, TITLE)?;
    let revision = fixture.revision_oid();
    let mut request = fixture.request(LocalMergeStrategy::Merge);
    request.target_branch = SHORT_BASE_BRANCH.to_owned();
    assert_eq!(
        refused(merge_local_pull_request(
            fixture.path(),
            &request,
            &green_gate(),
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            git_engine::StructuralPolicy::Disabled,
        )?),
        LocalMergeRefusal::TargetMoved {
            expected: fixture.base.to_string(),
            observed: Some(fixture.root.to_string()),
        },
    );
    assert_unchanged(&fixture, fixture.root, &revision);
    Ok(())
}

fn assert_target_rejected(
    fixture: &Fixture,
    target: &str,
    condition: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let revision = fixture.revision_oid();
    let mut request = fixture.request(LocalMergeStrategy::Merge);
    request.target_branch = target.to_owned();
    let result = merge_local_pull_request(
        fixture.path(),
        &request,
        &green_gate(),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Disabled,
    );
    let Err(Error::Validation { reason }) = result else {
        return Err(format!("expected target validation refusal: {result:?}").into());
    };
    assert!(reason.contains(&format!("{target:?}")), "{reason}");
    assert!(reason.contains(condition), "{reason}");
    assert_unchanged(fixture, fixture.base, &revision);
    Ok(())
}

#[test]
fn invalid_target_refusals_name_the_value_and_condition() -> Result<(), Box<dyn std::error::Error>>
{
    let fixture = Fixture::linear();
    let too_long = "a".repeat(git_engine::MAX_LOCAL_MERGE_TARGET_BRANCH_BYTES);
    let cases = [
        ("", "branch name must not be empty"),
        ("refs/heads/", "branch name must not be empty"),
        (REMOTE_TARGET_REF, "reference must be in refs/heads/"),
        (TAG_TARGET_REF, "reference must be in refs/heads/"),
        ("refs/local-prs/review", "reference must be in refs/heads/"),
        ("main~1", "Git branch name syntax"),
        ("bad..name", "Git branch name syntax"),
        ("-main", "Git branch name syntax"),
        ("HEAD", "Git branch name syntax"),
        ("main\0suffix", "Git branch name syntax"),
        (too_long.as_str(), "local branch reference exceeds its byte limit"),
    ];
    let mut refusals = 0;
    for (target, condition) in cases {
        assert_target_rejected(&fixture, target, condition)?;
        refusals += 1;
    }
    assert!(refusals >= INVALID_TARGET_FLOOR);
    Ok(())
}

#[test]
fn missing_local_target_does_not_resolve_a_remote_or_tag() -> Result<(), Box<dyn std::error::Error>>
{
    let fixture = Fixture::linear();
    fixture.repository.reference(REMOTE_TARGET_REF, fixture.base, false, TITLE)?;
    fixture.repository.reference(TAG_TARGET_REF, fixture.base, false, TITLE)?;
    assert_target_rejected(&fixture, MISSING_TARGET, "local branch reference does not exist")?;
    assert_target_rejected(&fixture, MISSING_TARGET_REF, "local branch reference does not exist")?;
    assert_eq!(fixture.repository.refname_to_id(REMOTE_TARGET_REF)?, fixture.base);
    assert_eq!(fixture.repository.refname_to_id(TAG_TARGET_REF)?, fixture.base);
    Ok(())
}

#[test]
fn symbolic_local_target_refusal_names_the_condition() -> Result<(), Box<dyn std::error::Error>> {
    let fixture = Fixture::linear();
    fixture.repository.reference_symbolic(SYMBOLIC_TARGET_REF, BASE_REF, false, TITLE)?;
    assert_target_rejected(
        &fixture,
        SYMBOLIC_TARGET,
        "local branch reference must be direct, not symbolic",
    )?;
    assert_eq!(
        fixture.repository.find_reference(SYMBOLIC_TARGET_REF)?.symbolic_target()?,
        Some(BASE_REF)
    );
    Ok(())
}

#[test]
fn independent_task_pull_requests_merge_in_order_after_partial_delivery_retry() {
    let fixture = Fixture::linear();
    let second =
        fixture.independent_pull_request(SECOND_PR_ID, SECOND_FILE_NAME, SECOND_TASK_CONTENT);
    let third = fixture.independent_pull_request(THIRD_PR_ID, THIRD_FILE_NAME, THIRD_TASK_CONTENT);
    let first_merge = merged_oid(
        merge_local_pull_request(
            fixture.path(),
            &fixture.request(LocalMergeStrategy::Merge),
            &green_gate(),
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            git_engine::StructuralPolicy::Enabled,
        )
        .expect("merge first task"),
    );
    let stale = refused(
        merge_local_pull_request_on_target(
            fixture.path(),
            &second,
            &fixture.base.to_string(),
            &green_gate(),
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            git_engine::StructuralPolicy::Enabled,
        )
        .expect("stale target refusal"),
    );
    assert!(matches!(stale, LocalMergeRefusal::TargetMoved { .. }));
    let red_gate = LocalMergeGate {
        checks: LocalCheckVerdict::Red { failed: vec![CHECK_NAME.to_owned()] },
        unresolved_threads: 0,
    };
    let refused_second = refused(
        merge_local_pull_request_on_target(
            fixture.path(),
            &second,
            &first_merge.to_string(),
            &red_gate,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            git_engine::StructuralPolicy::Enabled,
        )
        .expect("failed second gate"),
    );
    assert!(matches!(refused_second, LocalMergeRefusal::ChecksRed { .. }));
    assert_eq!(fixture.target_oid(), first_merge);
    let second_merge = merged_oid(
        merge_local_pull_request_on_target(
            fixture.path(),
            &second,
            &first_merge.to_string(),
            &green_gate(),
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            git_engine::StructuralPolicy::Enabled,
        )
        .expect("retry second task"),
    );
    let third_merge = merged_oid(
        merge_local_pull_request_on_target(
            fixture.path(),
            &third,
            &second_merge.to_string(),
            &green_gate(),
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            git_engine::StructuralPolicy::Enabled,
        )
        .expect("merge third task"),
    );
    assert_eq!(fixture.target_oid(), third_merge);
    let merged = fixture.repository.find_commit(third_merge).expect("delivered commit");
    assert_eq!(merged.parent_id(0).expect("target parent"), second_merge);
    let tree = merged.tree().expect("delivered tree");
    assert!(tree.len() >= 3);
    for (file_name, expected) in [
        (FILE_NAME, SECOND_CONTENT),
        (SECOND_FILE_NAME, SECOND_TASK_CONTENT),
        (THIRD_FILE_NAME, THIRD_TASK_CONTENT),
    ] {
        let entry = tree.get_name(file_name).expect("delivered file");
        let content = fixture.repository.find_blob(entry.id()).expect("delivered blob");
        assert_eq!(content.content(), expected.as_bytes());
    }
}

#[test]
fn cancelled_on_target_merge_keeps_target_and_pull_request_open() {
    let fixture = Fixture::linear();
    let target = fixture.target_oid();
    let revision = fixture.revision_oid();
    let result = merge_local_pull_request_on_target_with_rendezvous(
        fixture.path(),
        &fixture.request(LocalMergeStrategy::Merge),
        &target.to_string(),
        &green_gate(),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        || Err(Error::Flow { reason: FlowRejection::ExecutionChanged }),
        git_engine::StructuralPolicy::Enabled,
    );
    assert!(matches!(result, Err(Error::Flow { reason: FlowRejection::ExecutionChanged })));
    assert_unchanged(&fixture, target, &revision);
    let OpenLocalPullRequestOutcome::Found(pull_request) =
        open_local_pull_request(fixture.path(), &fixture.id())
            .expect("open cancelled pull request")
    else {
        panic!("cancelled pull request missing");
    };
    assert_eq!(pull_request.state, git_engine::LocalPullRequestState::Open);
}

#[test]
fn merge_commit_has_two_parents_and_moves_the_target_branch() {
    let fixture = Fixture::linear();
    let outcome = merge_local_pull_request(
        fixture.path(),
        &fixture.request(LocalMergeStrategy::Merge),
        &green_gate(),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .expect("merge");
    let oid = merged_oid(outcome);
    let commit = fixture.repository.find_commit(oid).expect("merge commit");
    assert_eq!(commit.parent_count(), 2);
    assert_eq!(commit.parent_id(0).expect("base parent"), fixture.base);
    assert_eq!(commit.parent_id(1).expect("head parent"), fixture.head);
    assert_eq!(fixture.target_oid(), oid);
    match open_local_pull_request(fixture.path(), &fixture.id()).expect("open merged pr") {
        OpenLocalPullRequestOutcome::Found(record) => {
            assert_eq!(record.state, git_engine::LocalPullRequestState::Merged);
            assert_eq!(record.merge_oid, Some(oid.to_string()));
        }
        outcome => panic!("unexpected open outcome: {outcome:?}"),
    }
}

#[test]
fn squash_creates_one_commit_with_requested_message_and_pr_tree() {
    let fixture = Fixture::linear();
    let mut request = fixture.request(LocalMergeStrategy::Squash);
    request.squash_message = Some(SQUASH_MESSAGE.to_owned());
    let oid = merged_oid(
        merge_local_pull_request(
            fixture.path(),
            &request,
            &green_gate(),
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            git_engine::StructuralPolicy::Enabled,
        )
        .expect("squash"),
    );
    let commit = fixture.repository.find_commit(oid).expect("squash commit");
    assert_eq!(commit.parent_count(), 1);
    assert_eq!(commit.message().expect("squash message"), format!("{SQUASH_MESSAGE}\n"));
    let head = fixture.repository.find_commit(fixture.head).expect("head");
    assert_eq!(commit.tree_id(), head.tree_id());
}

#[test]
fn merge_metadata_preserves_review_threads() {
    let fixture = Fixture::linear();
    let revision_oid = fixture.revision_oid();
    let outcome = create_local_review_thread(
        fixture.path(),
        &CreateLocalReviewThreadRequest {
            id: fixture.id(),
            expected_revision_oid: revision_oid,
            thread_id: THREAD_ID.to_owned(),
            comment_id: COMMENT_ID.to_owned(),
            author: LocalReviewAuthor::Human,
            body: COMMENT_BODY.to_owned(),
            created_at: 1,
            file_path: FILE_NAME.to_owned(),
            side: DiffSide::New,
            line: 1,
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("create review thread");
    assert!(matches!(outcome, LocalReviewThreadMutationOutcome::Updated { .. }));
    let outcome = set_local_review_thread_resolution(
        fixture.path(),
        &SetLocalReviewThreadResolutionRequest {
            id: fixture.id(),
            expected_revision_oid: fixture.revision_oid(),
            thread_id: THREAD_ID.to_owned(),
            resolved: true,
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("resolve review thread");
    assert!(matches!(outcome, LocalReviewThreadMutationOutcome::Updated { .. }));
    merged_oid(
        merge_local_pull_request(
            fixture.path(),
            &fixture.request(LocalMergeStrategy::Merge),
            &green_gate(),
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            git_engine::StructuralPolicy::Enabled,
        )
        .expect("merge"),
    );
    let metadata_oid = fixture
        .repository
        .refname_to_id(&format!("{LOCAL_PULL_REQUEST_REF_PREFIX}{ID}"))
        .expect("metadata ref");
    let metadata = fixture.repository.find_commit(metadata_oid).expect("metadata commit");
    let tree = metadata.tree().expect("metadata tree");
    let manifest = tree.get_name(MANIFEST_NAME).expect("manifest entry");
    let blob = fixture.repository.find_blob(manifest.id()).expect("manifest blob");
    let value: serde_json::Value = serde_json::from_slice(blob.content()).expect("manifest JSON");
    let threads = value["threads"].as_array().expect("thread collection");
    assert!(!threads.is_empty());
    let thread =
        threads.iter().find(|thread| thread["id"] == THREAD_ID).expect("preserved review thread");
    assert_eq!(thread["id"], THREAD_ID);
}

#[test]
fn red_checks_refuse_without_moving_refs() {
    let fixture = Fixture::linear();
    let target = fixture.target_oid();
    let revision = fixture.revision_oid();
    let gate = LocalMergeGate {
        checks: LocalCheckVerdict::Red { failed: vec![CHECK_NAME.to_owned()] },
        unresolved_threads: 0,
    };
    let reason = refused(
        merge_local_pull_request(
            fixture.path(),
            &fixture.request(LocalMergeStrategy::Merge),
            &gate,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            git_engine::StructuralPolicy::Enabled,
        )
        .expect("refusal"),
    );
    assert!(matches!(reason, LocalMergeRefusal::ChecksRed { .. }));
    assert_unchanged(&fixture, target, &revision);
}

#[test]
fn checks_not_run_refuse_without_moving_refs() {
    let fixture = Fixture::linear();
    let target = fixture.target_oid();
    let revision = fixture.revision_oid();
    let gate = LocalMergeGate { checks: LocalCheckVerdict::NotRun, unresolved_threads: 0 };
    let reason = refused(
        merge_local_pull_request(
            fixture.path(),
            &fixture.request(LocalMergeStrategy::Merge),
            &gate,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            git_engine::StructuralPolicy::Enabled,
        )
        .expect("refusal"),
    );
    assert_eq!(reason, LocalMergeRefusal::ChecksNotRun);
    assert_unchanged(&fixture, target, &revision);
}

#[test]
fn unresolved_threads_refuse_without_moving_refs() {
    let fixture = Fixture::linear();
    let target = fixture.target_oid();
    let revision = fixture.revision_oid();
    let gate = LocalMergeGate { checks: LocalCheckVerdict::Green, unresolved_threads: 1 };
    let reason = refused(
        merge_local_pull_request(
            fixture.path(),
            &fixture.request(LocalMergeStrategy::Merge),
            &gate,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            git_engine::StructuralPolicy::Enabled,
        )
        .expect("refusal"),
    );
    assert_eq!(reason, LocalMergeRefusal::UnresolvedThreads { count: 1 });
    assert_unchanged(&fixture, target, &revision);
}

#[test]
fn thread_committed_after_gate_read_refuses_merge_without_moving_refs() {
    let fixture = Fixture::linear();
    let stale_gate = green_gate();
    assert_eq!(
        unresolved_local_review_thread_count(fixture.path(), &fixture.id())
            .expect("initial thread count"),
        0
    );
    let outcome = create_local_review_thread(
        fixture.path(),
        &CreateLocalReviewThreadRequest {
            id: fixture.id(),
            expected_revision_oid: fixture.revision_oid(),
            thread_id: THREAD_ID.to_owned(),
            comment_id: COMMENT_ID.to_owned(),
            author: LocalReviewAuthor::Human,
            body: COMMENT_BODY.to_owned(),
            created_at: 1,
            file_path: FILE_NAME.to_owned(),
            side: DiffSide::New,
            line: 1,
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("commit unresolved thread");
    assert!(matches!(outcome, LocalReviewThreadMutationOutcome::Updated { .. }));
    let target = fixture.target_oid();
    let revision = fixture.revision_oid();
    let reason = refused(
        merge_local_pull_request(
            fixture.path(),
            &fixture.request(LocalMergeStrategy::Merge),
            &stale_gate,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            git_engine::StructuralPolicy::Enabled,
        )
        .expect("merge refusal"),
    );
    assert_eq!(reason, LocalMergeRefusal::UnresolvedThreads { count: 1 });
    assert_unchanged(&fixture, target, &revision);
}

#[test]
fn thread_committed_after_engine_count_refuses_merge_without_moving_target() {
    let fixture = Fixture::linear();
    let target = fixture.target_oid();
    let revision = fixture.revision_oid();
    let outcome = merge_local_pull_request_with_rendezvous(
        fixture.path(),
        &fixture.request(LocalMergeStrategy::Merge),
        &green_gate(),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        || {
            assert_eq!(
                unresolved_local_review_thread_count(fixture.path(), &fixture.id())
                    .expect("count before insertion"),
                0
            );
            let result = create_local_review_thread(
                fixture.path(),
                &CreateLocalReviewThreadRequest {
                    id: fixture.id(),
                    expected_revision_oid: revision.clone(),
                    thread_id: THREAD_ID.to_owned(),
                    comment_id: COMMENT_ID.to_owned(),
                    author: LocalReviewAuthor::Human,
                    body: COMMENT_BODY.to_owned(),
                    created_at: 1,
                    file_path: FILE_NAME.to_owned(),
                    side: DiffSide::New,
                    line: 1,
                },
                git_engine::GitEnvironmentPolicy::ScrubInherited,
            )
            .expect("insert concurrent thread");
            assert!(matches!(result, LocalReviewThreadMutationOutcome::Updated { .. }));
            Ok(())
        },
        git_engine::StructuralPolicy::Enabled,
    )
    .expect("merge refusal");
    assert_eq!(refused(outcome), LocalMergeRefusal::UnresolvedThreads { count: 1 });
    assert_eq!(fixture.target_oid(), target);
    assert_ne!(fixture.revision_oid(), revision);
}

#[test]
fn merged_pull_request_refuses_a_second_merge_without_moving_refs() {
    let fixture = Fixture::linear();
    let request = fixture.request(LocalMergeStrategy::Merge);
    merged_oid(
        merge_local_pull_request(
            fixture.path(),
            &request,
            &green_gate(),
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            git_engine::StructuralPolicy::Enabled,
        )
        .expect("merge"),
    );
    let target = fixture.target_oid();
    let revision = fixture.revision_oid();
    let reason = refused(
        merge_local_pull_request(
            fixture.path(),
            &request,
            &green_gate(),
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            git_engine::StructuralPolicy::Enabled,
        )
        .expect("refusal"),
    );
    assert_eq!(reason, LocalMergeRefusal::NotOpen);
    assert_unchanged(&fixture, target, &revision);
}

#[test]
fn moved_manifest_base_refuses_without_moving_refs() {
    let fixture = Fixture::linear();
    let target = fixture.target_oid();
    let revision = fixture.revision_oid();
    let mut request = fixture.request(LocalMergeStrategy::Merge);
    request.expected_base_oid = fixture.root.to_string();
    let reason = refused(
        merge_local_pull_request(
            fixture.path(),
            &request,
            &green_gate(),
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            git_engine::StructuralPolicy::Enabled,
        )
        .expect("refusal"),
    );
    assert!(matches!(reason, LocalMergeRefusal::BaseChanged { .. }));
    assert_unchanged(&fixture, target, &revision);
}

#[test]
fn moved_manifest_head_refuses_without_moving_refs() {
    let fixture = Fixture::linear();
    let target = fixture.target_oid();
    let revision = fixture.revision_oid();
    let mut request = fixture.request(LocalMergeStrategy::Merge);
    request.expected_head_oid = fixture.base.to_string();
    let reason = refused(
        merge_local_pull_request(
            fixture.path(),
            &request,
            &green_gate(),
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            git_engine::StructuralPolicy::Enabled,
        )
        .expect("refusal"),
    );
    assert!(matches!(reason, LocalMergeRefusal::HeadChanged { .. }));
    assert_unchanged(&fixture, target, &revision);
}

#[test]
fn moved_target_branch_refuses_without_moving_metadata() {
    let fixture = Fixture::linear();
    fixture.repository.reference(BASE_REF, fixture.root, true, "move target").expect("move target");
    let target = fixture.target_oid();
    let revision = fixture.revision_oid();
    let reason = refused(
        merge_local_pull_request(
            fixture.path(),
            &fixture.request(LocalMergeStrategy::Merge),
            &green_gate(),
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            git_engine::StructuralPolicy::Enabled,
        )
        .expect("refusal"),
    );
    assert!(matches!(reason, LocalMergeRefusal::TargetMoved { .. }));
    assert_unchanged(&fixture, target, &revision);
}

#[test]
fn conflict_reports_bounded_paths_without_moving_refs() {
    let fixture = Fixture::conflicting();
    let target = fixture.target_oid();
    let revision = fixture.revision_oid();
    let reason = refused(
        merge_local_pull_request(
            fixture.path(),
            &fixture.request(LocalMergeStrategy::Merge),
            &green_gate(),
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            git_engine::StructuralPolicy::Enabled,
        )
        .expect("refusal"),
    );
    match reason {
        LocalMergeRefusal::Conflicts { paths, truncated } => {
            assert!(!paths.is_empty(), "conflict fixture must produce paths");
            assert_eq!(paths, vec![FILE_NAME.to_owned()]);
            assert!(!truncated);
        }
        reason => panic!("unexpected refusal: {reason:?}"),
    }
    assert_unchanged(&fixture, target, &revision);
}

#[test]
fn dirty_checked_out_target_refuses() {
    let fixture = Fixture::linear();
    let worktree = fixture.linked_target_worktree();
    fs::write(worktree.join(FILE_NAME), DIRTY_CONTENT).expect("dirty worktree");
    let target = fixture.target_oid();
    let revision = fixture.revision_oid();
    let reason = refused(
        merge_local_pull_request(
            fixture.path(),
            &fixture.request(LocalMergeStrategy::Merge),
            &green_gate(),
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            git_engine::StructuralPolicy::Enabled,
        )
        .expect("refusal"),
    );
    assert_eq!(
        reason,
        LocalMergeRefusal::DirtyTargetWorktree {
            path: worktree.to_str().expect("utf8 worktree").to_owned(),
        }
    );
    assert_unchanged(&fixture, target, &revision);
}

#[test]
fn clean_checked_out_target_merges_without_touching_index_or_workdir() {
    let fixture = Fixture::linear();
    let worktree = fixture.linked_target_worktree();
    let linked = Repository::open(&worktree).expect("linked repository");
    let before_index = linked.index().expect("index").write_tree().expect("index tree");
    let before_content = fs::read(worktree.join(FILE_NAME)).expect("workdir file");
    let oid = merged_oid(
        merge_local_pull_request(
            fixture.path(),
            &fixture.request(LocalMergeStrategy::Merge),
            &green_gate(),
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            git_engine::StructuralPolicy::Enabled,
        )
        .expect("merge"),
    );
    let after_index = linked.index().expect("index").write_tree().expect("index tree");
    let after_content = fs::read(worktree.join(FILE_NAME)).expect("workdir file");
    assert_eq!(fixture.target_oid(), oid);
    assert_eq!(before_index, after_index);
    assert_eq!(before_content, after_content);
    assert_eq!(before_content, BASE_CONTENT.as_bytes());
}

#[test]
fn fixture_has_two_review_commits() {
    let fixture = Fixture::linear();
    let head = fixture.repository.find_commit(fixture.head).expect("head");
    let first = head.parent(0).expect("first review commit");
    assert_eq!(first.parent_id(0).expect("base parent"), fixture.base);
    assert_eq!(head.parent_count(), 1);
    assert_eq!(first.parent_count(), 1);
}
