use crate::common;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::thread;
use std::time::Duration;

use common::{
    bare_remote::{
        BareRemoteFixture, FETCH_REFSPEC, LOCAL_CONTENT, MAIN_REF, ORIGIN, TRACKED_FILE,
    },
    write_file,
};
use git_engine::{GitEnvironmentPolicy, amend_commit, create_commit};
use git2::{Oid, Repository};
use shared_errors::Error;
use shared_types::{CommitRequest, Signature};

const MESSAGE: &str = "record staged change";
const AUTHOR: &str = "Commit Author";
const EMAIL: &str = "commit@example.test";
const TIMESTAMP: i64 = 1_700_000_000;
const OFFSET: i32 = 60;
const AMENDED_CONTENT: &str = "amended content\n";
const AMENDED_MESSAGE: &str = "corrected commit message";
const UNSTAGED_CONTENT: &str = "unstaged content\n";
const FIRST_PARENT: usize = 0;
const HOOK_STDOUT: &str = "hook stdout marker";
const HOOK_STDERR: &str = "hook stderr marker";
const HOOK_FAILURE_STDOUT: &str = "pre-commit stdout failure reason";
const HOOK_FAILURE_STDERR: &str = "pre-commit stderr failure reason";
const OVERSIZED_HOOK_STDOUT_CHARS: usize = 4097;

fn request() -> CommitRequest {
    CommitRequest {
        message: MESSAGE.to_string(),
        author: Signature {
            name: AUTHOR.to_string(),
            email: EMAIL.to_string(),
            timestamp: TIMESTAMP,
            offset_minutes: OFFSET,
        },
        author_date: None,
        committer_date: None,
        no_verify: false,
    }
}

fn repo_path(repo: &Repository) -> &str {
    repo.workdir().unwrap().to_str().unwrap()
}

fn is_commit_refusal(error: &Error) -> bool {
    matches!(error, Error::Commit { .. })
}

fn is_validation_refusal(error: &Error) -> bool {
    matches!(error, Error::Validation { .. })
}

fn assert_refused(repo: &Repository, amend: bool, request: &CommitRequest) {
    assert_refused_as(repo, amend, request, is_commit_refusal);
}

fn assert_refused_as(
    repo: &Repository,
    amend: bool,
    request: &CommitRequest,
    expected: fn(&Error) -> bool,
) {
    let before = repo.head().unwrap().target().unwrap();
    let index_before = std::fs::read(repo.path().join("index")).unwrap();
    let result = if amend {
        amend_commit(repo_path(repo), request, GitEnvironmentPolicy::ScrubInherited)
    } else {
        create_commit(repo_path(repo), request, GitEnvironmentPolicy::ScrubInherited)
    };
    assert!(result.as_ref().err().is_some_and(expected), "{result:?}");
    assert_eq!(repo.head().unwrap().target().unwrap(), before);
    assert_eq!(std::fs::read(repo.path().join("index")).unwrap(), index_before);
}

#[test]
fn staged_commit_updates_branch_and_head_tree_without_unstaged_content() {
    let fixture = BareRemoteFixture::new("commit-staged");
    let repo = &fixture.local;
    test_support::configure_identity(repo, AUTHOR, EMAIL);
    let parent = repo.head().unwrap().target().unwrap();
    test_support::write_and_stage(repo, TRACKED_FILE, LOCAL_CONTENT);
    let expected_tree = repo.index().unwrap().write_tree().unwrap();
    write_file(repo.workdir().unwrap(), TRACKED_FILE, UNSTAGED_CONTENT);
    let outcome =
        create_commit(repo_path(repo), &request(), GitEnvironmentPolicy::ScrubInherited).unwrap();
    let oid = Oid::from_str(&outcome.commit_oid).unwrap();
    assert_eq!(repo.refname_to_id(MAIN_REF).unwrap(), oid);
    let head = repo.head().unwrap().peel_to_commit().unwrap();
    assert_eq!(head.id(), oid);
    assert_eq!(head.tree_id(), expected_tree);
    assert_eq!(head.parent_count(), 1);
    assert_eq!(head.parent_id(FIRST_PARENT).unwrap(), parent);
    assert_eq!(head.message().unwrap().trim_end(), MESSAGE);
    assert_eq!(head.author().name().unwrap(), AUTHOR);
    assert_eq!(head.author().email().unwrap(), EMAIL);
    assert_eq!(head.author().when().seconds(), TIMESTAMP);
    assert_eq!(head.author().when().offset_minutes(), OFFSET);
    assert_eq!(head.committer().name(), repo.signature().unwrap().name());
    let entry = head.tree().unwrap().get_path(Path::new(TRACKED_FILE)).unwrap();
    assert_eq!(repo.find_blob(entry.id()).unwrap().content(), LOCAL_CONTENT.as_bytes());
    assert_eq!(
        std::fs::read_to_string(repo.workdir().unwrap().join(TRACKED_FILE)).unwrap(),
        UNSTAGED_CONTENT
    );
}

#[test]
fn successful_commit_returns_hook_output_on_stderr_like_git() {
    let fixture = BareRemoteFixture::new("commit-hook-output");
    let repo = &fixture.local;
    let hook = repo.path().join("hooks/pre-commit");
    std::fs::write(
        &hook,
        format!("#!/bin/sh\nprintf '%s\\n' '{HOOK_STDOUT}'\nprintf '%s\\n' '{HOOK_STDERR}' >&2\n"),
    )
    .unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    test_support::write_and_stage(repo, TRACKED_FILE, LOCAL_CONTENT);
    let outcome =
        create_commit(repo_path(repo), &request(), GitEnvironmentPolicy::ScrubInherited).unwrap();
    let stdout = outcome.stdout.unwrap();
    let stderr = outcome.stderr.unwrap();
    assert!(!stdout.contains(HOOK_STDOUT), "{stdout:?}");
    assert!(stderr.contains(&format!("{HOOK_STDOUT}\n{HOOK_STDERR}\n")), "{stderr:?}");
}

#[test]
fn failed_commit_hook_preserves_stderr_after_oversized_stdout() {
    let fixture = BareRemoteFixture::new("commit-hook-stdout-failure");
    let repo = &fixture.local;
    let hook = repo.path().join("hooks/pre-commit");
    std::fs::write(
        &hook,
        format!(
            "#!/bin/sh\nprintf '%s\\n' '{HOOK_FAILURE_STDOUT}'\nprintf '%s\\n' '{}'\nprintf '%s\\n' '{HOOK_FAILURE_STDERR}' >&2\nexit 1\n",
            "x".repeat(OVERSIZED_HOOK_STDOUT_CHARS)
        ),
    )
        .expect("hook writable");
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755))
        .expect("hook executable");
    test_support::write_and_stage(repo, TRACKED_FILE, LOCAL_CONTENT);

    let error = git_engine::with_process_limit(Some(Duration::from_secs(10)), || {
        create_commit(repo_path(repo), &request(), GitEnvironmentPolicy::ScrubInherited)
    })
    .expect_err("hook refuses commit");
    match error {
        Error::Commit { detail, .. } => {
            assert!(detail.contains("pre-commit hook exited with status 1"), "{detail}");
            assert!(detail.contains(HOOK_FAILURE_STDOUT), "{detail}");
            assert!(detail.contains(HOOK_FAILURE_STDERR), "{detail}");
        }
        other => panic!("unexpected error: {other:?}"),
    }
}

#[test]
fn noisy_successful_hooks_use_bounded_streams_without_waiting_for_descendants() {
    let fixture = BareRemoteFixture::new("commit-bounded-hook");
    let repo = &fixture.local;
    let hook = repo.path().join("hooks/pre-commit");
    std::fs::write(&hook, "#!/bin/sh\ntest ! -f /dev/fd/1 || exit 42\nprintf 'retained hook output\\n' >&2\ndd if=/dev/zero bs=8192 count=256 2>/dev/null\n(sleep 3; printf 'late output') &\n").unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    test_support::write_and_stage(repo, TRACKED_FILE, LOCAL_CONTENT);
    let started = std::time::Instant::now();
    let outcome = git_engine::with_process_limit(Some(Duration::from_secs(10)), || {
        create_commit(repo_path(repo), &request(), GitEnvironmentPolicy::ScrubInherited)
    })
    .expect("large successful hook commits");
    assert!(started.elapsed() < Duration::from_secs(3));
    let stderr = outcome.stderr.expect("bounded hook output");
    assert!(stderr.starts_with("retained hook output\n"));
    assert_eq!(stderr.len(), 1024 * 1024);
}

#[test]
fn first_commit_on_unborn_head_has_no_parent() {
    let fixture = BareRemoteFixture::new("commit-unborn");
    let repo = Repository::init(fixture.root().join("unborn")).unwrap();
    repo.set_head(MAIN_REF).unwrap();
    test_support::configure_identity(&repo, AUTHOR, EMAIL);
    assert_eq!(repo.head().err().unwrap().code(), git2::ErrorCode::UnbornBranch);
    test_support::write_and_stage(&repo, TRACKED_FILE, LOCAL_CONTENT);
    let tree = repo.index().unwrap().write_tree().unwrap();
    let outcome =
        create_commit(repo_path(&repo), &request(), GitEnvironmentPolicy::ScrubInherited).unwrap();
    let head = repo.head().unwrap().peel_to_commit().unwrap();
    assert_eq!(head.id().to_string(), outcome.commit_oid);
    assert_eq!(repo.refname_to_id(MAIN_REF).unwrap(), head.id());
    assert_eq!(head.parent_count(), 0);
    assert_eq!(head.tree_id(), tree);
}

#[test]
fn amend_replaces_tip_and_preserves_parent() {
    let fixture = BareRemoteFixture::new("commit-amend");
    let repo = &fixture.local;
    test_support::write_and_stage(repo, TRACKED_FILE, LOCAL_CONTENT);
    let previous =
        create_commit(repo_path(repo), &request(), GitEnvironmentPolicy::ScrubInherited).unwrap();
    let tip = repo.find_commit(Oid::from_str(&previous.commit_oid).unwrap()).unwrap();
    assert!(tip.parent_count() > 0);
    test_support::write_and_stage(repo, TRACKED_FILE, AMENDED_CONTENT);
    let expected_tree = repo.index().unwrap().write_tree().unwrap();
    let amended =
        amend_commit(repo_path(repo), &request(), GitEnvironmentPolicy::ScrubInherited).unwrap();
    let head = repo.head().unwrap().peel_to_commit().unwrap();
    assert_ne!(amended.commit_oid, previous.commit_oid);
    assert_eq!(head.id().to_string(), amended.commit_oid);
    assert_eq!(repo.refname_to_id(MAIN_REF).unwrap(), head.id());
    assert_eq!(head.tree_id(), expected_tree);
    assert_eq!(head.parent_count(), tip.parent_count());
    for position in 0..tip.parent_count() as usize {
        assert_eq!(head.parent_id(position).unwrap(), tip.parent_id(position).unwrap());
    }
}

#[test]
fn unchanged_index_refuses_new_commit() {
    let fixture = BareRemoteFixture::new("commit-empty-index");
    fixture.dirty_worktree();
    assert_refused_as(&fixture.local, false, &request(), is_validation_refusal);
}

#[test]
fn message_only_amend_preserves_tree_and_parent() {
    let fixture = BareRemoteFixture::new("commit-message-only-amend");
    let repo = &fixture.local;
    test_support::write_and_stage(repo, TRACKED_FILE, LOCAL_CONTENT);
    create_commit(repo_path(repo), &request(), GitEnvironmentPolicy::ScrubInherited).unwrap();
    let previous = repo.head().unwrap().peel_to_commit().unwrap();
    assert_eq!(previous.parent_count(), 1);
    let previous_oid = previous.id();
    let previous_tree = previous.tree_id();
    let previous_parent = previous.parent_id(FIRST_PARENT).unwrap();
    let mut input = request();
    input.message = AMENDED_MESSAGE.to_string();
    let amended =
        amend_commit(repo_path(repo), &input, GitEnvironmentPolicy::ScrubInherited).unwrap();
    let head = repo.head().unwrap().peel_to_commit().unwrap();
    assert_ne!(head.id(), previous_oid);
    assert_eq!(head.id().to_string(), amended.commit_oid);
    assert_eq!(head.message().unwrap().trim_end(), AMENDED_MESSAGE);
    assert_eq!(head.tree_id(), previous_tree);
    assert_eq!(head.parent_count(), 1);
    assert_eq!(head.parent_id(FIRST_PARENT).unwrap(), previous_parent);
}

#[test]
fn unresolved_conflict_refuses_commit_and_amend_even_without_merge_state() {
    let fixture = BareRemoteFixture::new("commit-conflict");
    let (_, remote) = fixture.diverge();
    let repo = &fixture.local;
    repo.find_remote(ORIGIN).unwrap().fetch(&[FETCH_REFSPEC], None, None).unwrap();
    let annotated = repo.find_annotated_commit(remote).unwrap();
    repo.merge(&[&annotated], None, None).unwrap();
    assert!(repo.index().unwrap().has_conflicts());
    assert_refused(repo, false, &request());
    assert_refused(repo, true, &request());
    repo.cleanup_state().unwrap();
    assert_eq!(repo.state(), git2::RepositoryState::Clean);
    assert!(repo.index().unwrap().has_conflicts());
    assert_refused(repo, false, &request());
}

#[test]
fn committing_during_rebase_keeps_its_state() {
    let fixture = BareRemoteFixture::new("commit-rebase-state");
    let repo = &fixture.local;
    test_support::configure_identity(repo, AUTHOR, EMAIL);
    test_support::write_and_stage(repo, TRACKED_FILE, LOCAL_CONTENT);
    let directory = repo.path().join("rebase-merge");
    std::fs::create_dir(&directory).unwrap();
    let todo = directory.join("git-rebase-todo");
    std::fs::write(&todo, "break\n").unwrap();
    let before = repo.head().unwrap().target().unwrap();
    let created =
        create_commit(repo_path(repo), &request(), GitEnvironmentPolicy::ScrubInherited).unwrap();
    assert_ne!(before.to_string(), created.commit_oid);
    assert_eq!(repo.state(), git2::RepositoryState::RebaseMerge);
    assert_eq!(std::fs::read(&todo).unwrap(), b"break\n");
    amend_commit(repo_path(repo), &request(), GitEnvironmentPolicy::ScrubInherited).unwrap();
    assert_eq!(std::fs::read(&todo).unwrap(), b"break\n");
}

#[test]
fn deleting_last_index_entry_is_a_valid_commit() {
    let fixture = BareRemoteFixture::new("commit-delete-last");
    let repo = &fixture.local;
    let mut index = repo.index().unwrap();
    assert!(!index.is_empty());
    index.remove_path(Path::new(TRACKED_FILE)).unwrap();
    index.write().unwrap();
    create_commit(repo_path(repo), &request(), GitEnvironmentPolicy::ScrubInherited).unwrap();
    assert!(repo.head().unwrap().peel_to_tree().unwrap().is_empty());
}

#[test]
fn a_commit_that_outlasts_its_limit_ends_its_hooks_and_leaves_no_lock() {
    let fixture = BareRemoteFixture::new("commit-time-limit");
    let repo = &fixture.local;
    test_support::configure_identity(repo, AUTHOR, EMAIL);
    let before = repo.head().unwrap().target().unwrap();
    let marker = fixture.root().join("outlived");
    let hook = repo.path().join("hooks/pre-commit");
    std::fs::write(
        &hook,
        format!("#!/bin/sh\n(sleep 3; touch '{}') &\nsleep 60\n", marker.display()),
    )
    .unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    test_support::write_and_stage(repo, TRACKED_FILE, LOCAL_CONTENT);

    let result = git_engine::with_process_limit(Some(Duration::from_secs(1)), || {
        create_commit(repo_path(repo), &request(), GitEnvironmentPolicy::ScrubInherited)
    });

    assert!(matches!(result, Err(Error::OperationTimedOut { .. })), "{result:?}");
    assert!(!repo.path().join("index.lock").exists());
    thread::sleep(Duration::from_secs(4));
    assert!(!marker.exists(), "a process of the hook outlived the limit");
    std::fs::remove_file(&hook).unwrap();
    create_commit(repo_path(repo), &request(), GitEnvironmentPolicy::ScrubInherited).unwrap();
    assert_ne!(repo.head().unwrap().target().unwrap(), before);
}

#[test]
fn a_stopped_commit_ends_its_hook_and_writes_nothing() {
    let fixture = BareRemoteFixture::new("commit-hook-stopped");
    let repo = &fixture.local;
    let started = repo.path().join("hook-started");
    let hook = repo.path().join("hooks/pre-commit");
    let script = format!("#!/bin/sh\ntouch '{}'\nsleep 60\n", started.display());
    std::fs::write(&hook, script).unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    test_support::write_and_stage(repo, TRACKED_FILE, LOCAL_CONTENT);
    let head = repo.head().unwrap().target().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let asked = Arc::clone(&stop);
    let watcher = std::thread::spawn(move || {
        while !started.exists() {
            std::thread::sleep(Duration::from_millis(10));
        }
        asked.store(true, Ordering::Release);
    });
    let began = Instant::now();
    let outcome = git_engine::with_process_stop(Some(stop), || {
        create_commit(repo_path(repo), &request(), GitEnvironmentPolicy::ScrubInherited)
    });
    watcher.join().unwrap();
    assert!(outcome.is_err());
    assert!(began.elapsed() < Duration::from_secs(30));
    assert_eq!(repo.head().unwrap().target().unwrap(), head);
}

#[test]
fn a_stop_after_the_commit_ends_only_the_post_commit_hook() {
    let fixture = BareRemoteFixture::new("commit-hook-stopped-late");
    let repo = &fixture.local;
    let started = repo.path().join("hook-started");
    let committed = repo.path().join("transaction-committed");
    for (name, script) in [
        ("post-commit", format!("#!/bin/sh\ntouch '{}'\nsleep 60\n", started.display())),
        (
            "reference-transaction",
            format!(
                "#!/bin/sh\nif [ \"$1\" = committed ]; then sleep 1; touch '{}'; fi\n",
                committed.display()
            ),
        ),
    ] {
        let hook = repo.path().join("hooks").join(name);
        std::fs::write(&hook, script).unwrap();
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    test_support::write_and_stage(repo, TRACKED_FILE, LOCAL_CONTENT);
    let head = repo.head().unwrap().target().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let asked = Arc::clone(&stop);
    let watcher = std::thread::spawn(move || {
        while !started.exists() {
            std::thread::sleep(Duration::from_millis(10));
        }
        asked.store(true, Ordering::Release);
    });
    let began = Instant::now();
    let outcome = git_engine::with_process_stop(Some(stop), || {
        create_commit(repo_path(repo), &request(), GitEnvironmentPolicy::ScrubInherited)
    });
    watcher.join().unwrap();
    assert!(outcome.is_ok());
    assert!(committed.exists());
    assert!(began.elapsed() < Duration::from_secs(30));
    assert_ne!(repo.head().unwrap().target().unwrap(), head);
}
