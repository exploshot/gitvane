use crate::common;

use std::os::unix::fs::PermissionsExt;
use std::path::Path;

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

fn stage(repo: &Repository, content: &str) {
    write_file(repo.workdir().unwrap(), TRACKED_FILE, content);
    let mut index = repo.index().unwrap();
    index.add_path(Path::new(TRACKED_FILE)).unwrap();
    index.write().unwrap();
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
    let parent = repo.head().unwrap().target().unwrap();
    stage(repo, LOCAL_CONTENT);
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
    stage(repo, LOCAL_CONTENT);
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
    stage(repo, LOCAL_CONTENT);

    let error = create_commit(repo_path(repo), &request(), GitEnvironmentPolicy::ScrubInherited)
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
fn first_commit_on_unborn_head_has_no_parent() {
    let fixture = BareRemoteFixture::new("commit-unborn");
    let repo = Repository::init(fixture.root().join("unborn")).unwrap();
    repo.set_head(MAIN_REF).unwrap();
    assert_eq!(repo.head().err().unwrap().code(), git2::ErrorCode::UnbornBranch);
    stage(&repo, LOCAL_CONTENT);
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
    stage(repo, LOCAL_CONTENT);
    let previous =
        create_commit(repo_path(repo), &request(), GitEnvironmentPolicy::ScrubInherited).unwrap();
    let tip = repo.find_commit(Oid::from_str(&previous.commit_oid).unwrap()).unwrap();
    assert!(tip.parent_count() > 0);
    stage(repo, AMENDED_CONTENT);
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
fn amend_root_preserves_root_topology() {
    let fixture = BareRemoteFixture::new("commit-amend-root");
    let repo = &fixture.local;
    assert_eq!(repo.head().unwrap().peel_to_commit().unwrap().parent_count(), 0);
    stage(repo, LOCAL_CONTENT);
    amend_commit(repo_path(repo), &request(), GitEnvironmentPolicy::ScrubInherited).unwrap();
    assert_eq!(repo.head().unwrap().peel_to_commit().unwrap().parent_count(), 0);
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
    stage(repo, LOCAL_CONTENT);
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
fn message_only_amend_preserves_root_topology() {
    let fixture = BareRemoteFixture::new("commit-root-message-only-amend");
    let repo = &fixture.local;
    let previous = repo.head().unwrap().peel_to_commit().unwrap();
    assert_eq!(previous.parent_count(), 0);
    let previous_oid = previous.id();
    let previous_tree = previous.tree_id();
    let mut input = request();
    input.message = AMENDED_MESSAGE.to_string();
    let amended =
        amend_commit(repo_path(repo), &input, GitEnvironmentPolicy::ScrubInherited).unwrap();
    let head = repo.head().unwrap().peel_to_commit().unwrap();
    assert_ne!(head.id(), previous_oid);
    assert_eq!(head.id().to_string(), amended.commit_oid);
    assert_eq!(head.message().unwrap().trim_end(), AMENDED_MESSAGE);
    assert_eq!(head.tree_id(), previous_tree);
    assert_eq!(head.parent_count(), 0);
}

#[test]
fn empty_message_refuses_commit_and_amend() {
    let fixture = BareRemoteFixture::new("commit-empty-message");
    stage(&fixture.local, LOCAL_CONTENT);
    let mut input = request();
    input.message = " \t\n".to_string();
    assert_refused(&fixture.local, false, &input);
    assert_refused(&fixture.local, true, &input);
}

#[test]
fn nul_message_is_typed_refusal() {
    let fixture = BareRemoteFixture::new("commit-nul-message");
    stage(&fixture.local, LOCAL_CONTENT);
    let mut input = request();
    input.message.push('\0');
    assert_refused(&fixture.local, false, &input);
}

#[test]
fn malformed_signature_refuses_commit_and_amend() {
    let fixture = BareRemoteFixture::new("commit-invalid-signature");
    stage(&fixture.local, LOCAL_CONTENT);
    let mut input = request();
    input.author.name = "bad\nname".to_string();
    assert_refused(&fixture.local, false, &input);
    assert_refused(&fixture.local, true, &input);
    input = request();
    input.author.email.clear();
    assert_refused(&fixture.local, false, &input);
    input = request();
    input.author.offset_minutes = i32::MIN;
    assert_refused(&fixture.local, false, &input);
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
fn resolved_merge_state_still_refuses_commit_and_amend() {
    let fixture = BareRemoteFixture::new("commit-merge-state");
    let repo = &fixture.local;
    stage(repo, LOCAL_CONTENT);
    let head = repo.head().unwrap().target().unwrap();
    std::fs::write(repo.path().join("MERGE_HEAD"), format!("{head}\n")).unwrap();
    assert_eq!(repo.state(), git2::RepositoryState::Merge);
    assert!(!repo.index().unwrap().is_empty());
    assert!(!repo.index().unwrap().has_conflicts());
    assert_refused(repo, false, &request());
    assert_refused(repo, true, &request());
}

#[test]
fn rebase_state_refuses_commit_and_amend() {
    let fixture = BareRemoteFixture::new("commit-rebase-state");
    let repo = &fixture.local;
    stage(repo, LOCAL_CONTENT);
    std::fs::create_dir(repo.path().join("rebase-merge")).unwrap();
    assert_eq!(repo.state(), git2::RepositoryState::RebaseMerge);
    assert_refused(repo, false, &request());
    assert_refused(repo, true, &request());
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
fn empty_unborn_index_and_unborn_amend_are_typed_refusals() {
    let fixture = BareRemoteFixture::new("commit-empty-unborn");
    let repo = Repository::init(fixture.root().join("unborn")).unwrap();
    assert!(matches!(
        create_commit(repo_path(&repo), &request(), GitEnvironmentPolicy::ScrubInherited),
        Err(Error::Validation { .. })
    ));
    stage(&repo, LOCAL_CONTENT);
    assert!(matches!(
        amend_commit(repo_path(&repo), &request(), GitEnvironmentPolicy::ScrubInherited),
        Err(Error::Commit { .. })
    ));
    assert_eq!(repo.head().err().unwrap().code(), git2::ErrorCode::UnbornBranch);
}
