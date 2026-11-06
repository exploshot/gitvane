use std::path::Path;

use git_engine::{
    add_detached_worktree, checkout_branch, checkout_commit, create_patch_from_commit,
    list_worktrees,
};
use git2::{BranchType, Diff, ErrorCode, Oid, Repository, Signature};
use shared_errors::Error;
use shared_types::CheckoutRequest;
use tempfile::TempDir;

#[cfg(unix)]
use crate::common::script_fixture;

const FILE: &str = "history.txt";
const INITIAL: &str = "initial\n";
const CHANGED: &str = "changed\n";
const DIRTY: &str = "dirty\n";
const WORKTREE_NAME: &str = "from-commit";
const WORKTREE_PATH: &str = "from-commit";
const WORKTREE_ADMIN_DIR: &str = "worktrees";
const EXPECTED_WORKTREE_COUNT: usize = 2;
const MINIMUM_WORKTREE_POPULATION: usize = 1;
const DIFF_HEADER: &str = "diff --git ";
const OVERLONG_FILENAME_LENGTH: usize = 256;
const FILE_MODE: i32 = 0o100644;
const PREEXISTING_FILE: &str = "keep.txt";
const CREATED_WORKTREE_COUNT: usize = 1;
const ROLLED_BACK_WORKTREE_COUNT: usize = 0;
#[cfg(unix)]
const HOOK_ARGS: &str = "post-checkout.args";
#[cfg(unix)]
const FILTERED_FILE: &str = "filtered.txt";
#[cfg(unix)]
const ATTRIBUTE_FILE: &str = ".gitattributes";
#[cfg(unix)]
const PARTIAL_FILE: &str = "partial.txt";
#[cfg(unix)]
const FILTER_MARKER: &str = "filter-ran";
#[cfg(unix)]
const CHECKOUT_BRANCH: &str = "older";
#[cfg(unix)]
const CORRUPT_GITLINK_ACTION: &str = "printf 'gitdir: /invalid\\n' > \"$GIT_WORK_TREE/.git\"";
#[cfg(unix)]
const PARTIAL_FILE_ACTION: &str = "printf 'partial\\n' > \"$GIT_WORK_TREE/partial.txt\"";
#[cfg(unix)]
const OVERSIZED_GITLINK_BYTES: usize = 1024 * 1024;
#[cfg(unix)]
const WORKTREE_LINK_TOO_LONG: &str = "worktree link file exceeds maximum length";

struct Fixture {
    root: TempDir,
    repo: Repository,
    first: Oid,
    second: Oid,
}

impl Fixture {
    fn new() -> Self {
        let root = TempDir::new().expect("fixture directory");
        let repo = Repository::init(root.path()).expect("fixture repository");
        std::fs::write(root.path().join(FILE), INITIAL).expect("initial file");
        let first = commit_file(&repo, "initial commit");
        std::fs::write(root.path().join(FILE), CHANGED).expect("changed file");
        let second = commit_file(&repo, "changed commit");
        Self { root, repo, first, second }
    }

    fn path(&self) -> &str {
        self.root.path().to_str().expect("UTF-8 fixture path")
    }
}

fn commit_file(repo: &Repository, message: &str) -> Oid {
    let mut index = repo.index().expect("index");
    index.add_path(Path::new(FILE)).expect("stage file");
    index.write().expect("write index");
    let tree_id = index.write_tree().expect("tree id");
    let tree = repo.find_tree(tree_id).expect("tree");
    let signature = Signature::now("Test", "test@example.test").expect("signature");
    match repo.head() {
        Ok(head) => {
            let parent = head.peel_to_commit().expect("parent");
            repo.commit(Some("HEAD"), &signature, &signature, message, &tree, &[&parent])
                .expect("commit")
        }
        Err(err) if err.code() == ErrorCode::UnbornBranch => repo
            .commit(Some("HEAD"), &signature, &signature, message, &tree, &[])
            .expect("root commit"),
        Err(err) => panic!("unexpected HEAD error: {err}"),
    }
}

#[cfg(unix)]
fn failing_filtered_commit(fixture: &Fixture, action: &str) -> Oid {
    let script = fixture.root.path().join("filter.sh");
    let marker = fixture.root.path().join(FILTER_MARKER);
    script_fixture::write_executable(
        &script,
        &format!("#!/bin/sh\nprintf 'ran\\n' > '{}'\n{action}\nexit 1\n", marker.display()),
    );
    let mut config = fixture.repo.config().expect("repository config");
    config
        .set_str("filter.fixture.smudge", script.to_str().expect("UTF-8 script path"))
        .expect("filter configuration");
    config.set_bool("filter.fixture.required", true).expect("required filter");
    let mut builder = fixture.repo.treebuilder(None).expect("tree builder");
    let attributes = fixture.repo.blob(b"filtered.txt filter=fixture\n").expect("attributes");
    let blob = fixture.repo.blob(INITIAL.as_bytes()).expect("blob");
    builder.insert(ATTRIBUTE_FILE, attributes, FILE_MODE).expect("attributes entry");
    builder.insert(FILTERED_FILE, blob, FILE_MODE).expect("filtered entry");
    let tree = fixture.repo.find_tree(builder.write().expect("tree id")).expect("tree");
    let signature = Signature::now("Test", "test@example.test").expect("signature");
    fixture
        .repo
        .commit(None, &signature, &signature, "filtered checkout", &tree, &[])
        .expect("commit object")
}

#[cfg(unix)]
#[test]
fn checkout_commit_runs_configured_post_checkout_hook_after_detaching_head() {
    let fixture = Fixture::new();
    let hooks = fixture.root.path().join("hooks");
    std::fs::create_dir(&hooks).expect("hooks directory");
    script_fixture::write_executable(
        &hooks.join("post-checkout"),
        "#!/bin/sh\nprintf '%s|%s|%s|%s' \"$1\" \"$2\" \"$3\" \"$(git rev-parse --is-inside-work-tree)\" > post-checkout.args\n",
    );
    fixture
        .repo
        .config()
        .expect("config")
        .set_str("core.hooksPath", "hooks")
        .expect("relative hooks path");
    checkout_commit(
        fixture.path(),
        &fixture.first.to_string(),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("checkout");
    assert_eq!(
        std::fs::read_to_string(fixture.root.path().join(HOOK_ARGS)).expect("hook output"),
        format!("{}|{}|1|true", fixture.second, fixture.first)
    );
}

#[cfg(unix)]
#[test]
fn checkout_commit_reports_failed_hook_after_updating_head() {
    let fixture = Fixture::new();
    let hooks = fixture.root.path().join("hooks");
    std::fs::create_dir(&hooks).expect("hooks directory");
    script_fixture::write_executable(
        &hooks.join("post-checkout"),
        "#!/bin/sh\nprintf 'ran\\n' > post-checkout.args\nexit 1\n",
    );
    fixture
        .repo
        .config()
        .expect("config")
        .set_str("core.hooksPath", "hooks")
        .expect("relative hooks path");
    let error = checkout_commit(
        fixture.path(),
        &fixture.first.to_string(),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect_err("failed hook must be reported");
    assert!(matches!(error, Error::Worktree { .. }));
    assert_eq!(
        std::fs::read_to_string(fixture.root.path().join(HOOK_ARGS)).expect("hook output"),
        "ran\n"
    );
    assert!(fixture.repo.head_detached().expect("detached state"));
    assert_eq!(fixture.repo.head().expect("HEAD").target(), Some(fixture.first));
}

#[cfg(unix)]
#[test]
fn checkout_branch_runs_post_checkout_hook_with_attached_head() {
    let fixture = Fixture::new();
    let first = fixture.repo.find_commit(fixture.first).expect("first commit");
    fixture.repo.branch(CHECKOUT_BRANCH, &first, false).expect("branch");
    let hooks = fixture.root.path().join("hooks");
    std::fs::create_dir(&hooks).expect("hooks directory");
    script_fixture::write_executable(
        &hooks.join("post-checkout"),
        "#!/bin/sh\nprintf '%s|%s|%s|%s' \"$1\" \"$2\" \"$3\" \"$(git symbolic-ref -q --short HEAD)\" > post-checkout.args\n",
    );
    fixture
        .repo
        .config()
        .expect("config")
        .set_str("core.hooksPath", "hooks")
        .expect("relative hooks path");
    checkout_branch(
        fixture.path(),
        &CheckoutRequest { target: CHECKOUT_BRANCH.to_owned() },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("branch checkout");
    assert_eq!(
        std::fs::read_to_string(fixture.root.path().join(HOOK_ARGS)).expect("hook output"),
        format!("{}|{}|1|{CHECKOUT_BRANCH}", fixture.second, fixture.first)
    );
}

#[cfg(unix)]
#[test]
fn failed_partial_worktree_add_removes_filter_created_content() {
    let fixture = Fixture::new();
    let commit = failing_filtered_commit(&fixture, PARTIAL_FILE_ACTION);
    let error = add_detached_worktree(
        fixture.path(),
        WORKTREE_NAME,
        WORKTREE_PATH,
        &commit.to_string(),
        git_engine::WorktreePlacement::ContainedInRepository,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect_err("required smudge filter must fail");
    assert!(fixture.root.path().join(FILTER_MARKER).exists());
    assert!(matches!(error, Error::Worktree { .. }));
    assert!(!fixture.root.path().join(WORKTREE_PATH).join(PARTIAL_FILE).exists());
    assert!(!fixture.root.path().join(WORKTREE_PATH).exists());
    assert!(!fixture.repo.commondir().join(WORKTREE_ADMIN_DIR).join(WORKTREE_NAME).exists());
    assert_eq!(fixture.repo.worktrees().expect("registrations").len(), ROLLED_BACK_WORKTREE_COUNT);
}

#[cfg(unix)]
#[test]
fn failed_worktree_rollback_preserves_original_and_cleanup_errors() {
    let fixture = Fixture::new();
    let commit = failing_filtered_commit(&fixture, CORRUPT_GITLINK_ACTION);
    let error = add_detached_worktree(
        fixture.path(),
        WORKTREE_NAME,
        WORKTREE_PATH,
        &commit.to_string(),
        git_engine::WorktreePlacement::ContainedInRepository,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect_err("required smudge filter must fail");
    assert!(fixture.root.path().join(FILTER_MARKER).exists());
    match error {
        Error::WorktreeRollbackFailed { original, rollback_detail } => {
            assert!(matches!(*original, Error::Worktree { .. }));
            assert!(!rollback_detail.is_empty());
        }
        other => panic!("expected rollback failure, got {other:?}"),
    }
}

#[cfg(unix)]
#[test]
fn oversized_worktree_gitlink_is_refused_during_failed_add_rollback() {
    let fixture = Fixture::new();
    let action = format!(
        "dd if=/dev/zero of=\"$GIT_WORK_TREE/.git\" bs={OVERSIZED_GITLINK_BYTES} count=1 2>/dev/null"
    );
    let commit = failing_filtered_commit(&fixture, &action);
    let error = add_detached_worktree(
        fixture.path(),
        WORKTREE_NAME,
        WORKTREE_PATH,
        &commit.to_string(),
        git_engine::WorktreePlacement::ContainedInRepository,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect_err("required smudge filter must fail");
    assert!(fixture.root.path().join(FILTER_MARKER).exists());
    let gitlink = fixture.root.path().join(WORKTREE_PATH).join(".git");
    assert_eq!(
        std::fs::metadata(&gitlink).expect("oversized gitlink must remain").len(),
        OVERSIZED_GITLINK_BYTES as u64
    );
    match error {
        Error::WorktreeRollbackFailed { original, rollback_detail } => {
            assert!(matches!(*original, Error::Worktree { operation: "add", .. }));
            assert!(rollback_detail.contains(WORKTREE_LINK_TOO_LONG));
        }
        other => panic!("expected typed rollback refusal, got {other:?}"),
    }
}

#[test]
fn checkout_arbitrary_commit_detaches_head_without_moving_branch() {
    let fixture = Fixture::new();
    let branch = fixture.repo.head().expect("HEAD").name().expect("branch ref").to_string();
    let outcome = checkout_commit(
        fixture.path(),
        &fixture.first.to_string(),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("checkout");
    assert_eq!(outcome.head_oid.as_deref(), Some(fixture.first.to_string().as_str()));
    assert_eq!(outcome.branch_name, None);
    assert!(fixture.repo.head_detached().expect("detached state"));
    assert_eq!(fixture.repo.refname_to_id(&branch).expect("branch"), fixture.second);
    assert_eq!(std::fs::read_to_string(fixture.root.path().join(FILE)).expect("file"), INITIAL);
}

#[test]
fn checkout_commit_ignores_a_branch_named_like_the_oid() {
    let fixture = Fixture::new();
    let second = fixture.repo.find_commit(fixture.second).expect("second commit");
    fixture.repo.branch(&fixture.first.to_string(), &second, false).expect("OID-shaped branch");
    let outcome = checkout_commit(
        fixture.path(),
        &fixture.first.to_string(),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("checkout");
    assert_eq!(outcome.branch_name, None);
    assert_eq!(outcome.head_oid.as_deref(), Some(fixture.first.to_string().as_str()));
    assert!(fixture.repo.head_detached().expect("detached state"));
    let collision = fixture
        .repo
        .find_branch(&fixture.first.to_string(), BranchType::Local)
        .expect("collision branch");
    assert_eq!(collision.get().target(), Some(fixture.second));
}

#[test]
fn dirty_checkout_refuses_without_changing_head_or_bytes() {
    let fixture = Fixture::new();
    std::fs::write(fixture.root.path().join(FILE), DIRTY).expect("dirty file");
    let error = checkout_commit(
        fixture.path(),
        &fixture.first.to_string(),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect_err("dirty checkout must refuse");
    assert!(matches!(error, Error::Git { operation: "checkout_refused", .. }));
    assert!(!fixture.repo.head_detached().expect("attached state"));
    assert_eq!(fixture.repo.head().expect("HEAD").target(), Some(fixture.second));
    assert_eq!(std::fs::read_to_string(fixture.root.path().join(FILE)).expect("file"), DIRTY);
}

#[test]
fn arbitrary_commit_worktree_is_detached_and_creates_no_branch() {
    let fixture = Fixture::new();
    let state = add_detached_worktree(
        fixture.path(),
        WORKTREE_NAME,
        WORKTREE_PATH,
        &fixture.first.to_string(),
        git_engine::WorktreePlacement::ContainedInRepository,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("detached worktree");
    assert_eq!(state.worktree.head_oid.as_deref(), Some(fixture.first.to_string().as_str()));
    assert_eq!(state.worktree.branch_name, None);
    let linked = Repository::open(fixture.root.path().join(WORKTREE_PATH)).expect("linked repo");
    assert!(linked.head_detached().expect("detached state"));
    assert_eq!(
        std::fs::read_to_string(fixture.root.path().join(WORKTREE_PATH).join(FILE)).expect("file"),
        INITIAL
    );
    let branch = match fixture.repo.find_branch(WORKTREE_NAME, BranchType::Local) {
        Ok(_) => panic!("temporary branch must be removed"),
        Err(err) => err,
    };
    assert_eq!(branch.code(), ErrorCode::NotFound);
    let records = list_worktrees(fixture.path()).expect("worktrees");
    assert!(records.len() >= MINIMUM_WORKTREE_POPULATION);
    assert_eq!(records.len(), EXPECTED_WORKTREE_COUNT);
}

#[test]
fn failed_worktree_checkout_removes_directory_registration_and_branch() {
    let fixture = Fixture::new();
    let target = fixture.root.path().join(WORKTREE_PATH);
    let blob = fixture.repo.blob(INITIAL.as_bytes()).expect("blob");
    let mut builder = fixture.repo.treebuilder(None).expect("tree builder");
    builder
        .insert("x".repeat(OVERLONG_FILENAME_LENGTH), blob, FILE_MODE)
        .expect("overlong tree entry");
    let tree_id = builder.write().expect("tree id");
    let tree = fixture.repo.find_tree(tree_id).expect("tree");
    let signature = Signature::now("Test", "test@example.test").expect("signature");
    let overlong_commit = fixture
        .repo
        .commit(None, &signature, &signature, "overlong checkout", &tree, &[])
        .expect("commit object");
    let error = add_detached_worktree(
        fixture.path(),
        WORKTREE_NAME,
        WORKTREE_PATH,
        &overlong_commit.to_string(),
        git_engine::WorktreePlacement::ContainedInRepository,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect_err("checkout must reject an overlong filename");
    assert!(matches!(error, Error::Git { .. }));
    assert!(!target.exists());
    assert!(!fixture.repo.commondir().join(WORKTREE_ADMIN_DIR).join(WORKTREE_NAME).exists());
    assert_eq!(
        fixture.repo.worktrees().expect("registrations after rollback").len(),
        ROLLED_BACK_WORKTREE_COUNT
    );
    let branch = match fixture.repo.find_branch(WORKTREE_NAME, BranchType::Local) {
        Ok(_) => panic!("temporary branch must be removed"),
        Err(error) => error,
    };
    assert_eq!(branch.code(), ErrorCode::NotFound);

    let retry = add_detached_worktree(
        fixture.path(),
        WORKTREE_NAME,
        WORKTREE_PATH,
        &fixture.first.to_string(),
        git_engine::WorktreePlacement::ContainedInRepository,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("same-name retry must succeed");
    assert_eq!(retry.worktree.branch_name, None);
    assert_eq!(
        fixture.repo.worktrees().expect("registration after retry").len(),
        CREATED_WORKTREE_COUNT
    );
}

#[test]
fn preexisting_worktree_target_is_preserved() {
    let fixture = Fixture::new();
    let target = fixture.root.path().join(WORKTREE_PATH);
    std::fs::create_dir(&target).expect("preexisting target");
    std::fs::write(target.join(PREEXISTING_FILE), INITIAL).expect("preexisting content");
    let error = add_detached_worktree(
        fixture.path(),
        WORKTREE_NAME,
        WORKTREE_PATH,
        &fixture.first.to_string(),
        git_engine::WorktreePlacement::ContainedInRepository,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect_err("existing target must be refused");
    assert!(matches!(error, Error::Worktree { .. }));
    assert_eq!(
        std::fs::read_to_string(target.join(PREEXISTING_FILE)).expect("preserved file"),
        INITIAL
    );
    assert_eq!(fixture.repo.worktrees().expect("registrations").len(), ROLLED_BACK_WORKTREE_COUNT);
    let branch = match fixture.repo.find_branch(WORKTREE_NAME, BranchType::Local) {
        Ok(_) => panic!("temporary branch must be removed"),
        Err(error) => error,
    };
    assert_eq!(branch.code(), ErrorCode::NotFound);
}

#[test]
fn preexisting_worktree_admin_directory_is_preserved() {
    let fixture = Fixture::new();
    let admin = fixture.repo.commondir().join(WORKTREE_ADMIN_DIR).join(WORKTREE_NAME);
    std::fs::create_dir_all(&admin).expect("preexisting admin");
    std::fs::write(admin.join(PREEXISTING_FILE), INITIAL).expect("preexisting admin content");
    let error = add_detached_worktree(
        fixture.path(),
        WORKTREE_NAME,
        WORKTREE_PATH,
        &fixture.first.to_string(),
        git_engine::WorktreePlacement::ContainedInRepository,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect_err("existing admin must be refused");
    assert!(matches!(error, Error::Worktree { .. }));
    assert_eq!(
        std::fs::read_to_string(admin.join(PREEXISTING_FILE)).expect("preserved admin content"),
        INITIAL
    );
    assert!(!fixture.root.path().join(WORKTREE_PATH).exists());
}

#[test]
fn generated_commit_patch_contains_a_real_diff() {
    let fixture = Fixture::new();
    let patch = create_patch_from_commit(fixture.path(), &fixture.second.to_string())
        .expect("commit patch");
    let diff_start = patch.find(DIFF_HEADER).expect("diff header");
    let diff = Diff::from_buffer(&patch.as_bytes()[diff_start..]).expect("parse exported diff");
    assert_eq!(diff.deltas().len(), 1);
    assert!(patch.contains("Subject:"));
    assert!(patch.contains("changed commit"));
}

#[test]
fn empty_commit_does_not_export_a_header_only_patch() {
    let fixture = Fixture::new();
    let empty = commit_file(&fixture.repo, "empty commit");
    let error = create_patch_from_commit(fixture.path(), &empty.to_string())
        .expect_err("empty commit patch must refuse");
    assert!(matches!(error, Error::Validation { .. }));
}
