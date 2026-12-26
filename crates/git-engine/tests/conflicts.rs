use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process;
use test_support::commit_staged_to;

use git2::{Oid, Repository, WorktreeAddOptions, build::CheckoutBuilder};
use shared_errors::Error;
use shared_types::{
    ConflictAgentNodeIdentity, ConflictResolution, ConflictResolutionChoice, StackId,
    StackOperationId,
};
use test_support::{stage, test_signature, write_file};

const EXPECTED_CONFLICT_COUNT: usize = 1;
const EXPECTED_HUNK_COUNT: usize = 1;
const CONFLICT_FILE: &str = "conflict.txt";
const SECOND_CONFLICT_FILE: &str = "conflict-dir/second-conflict.txt";
const INITIAL_CONTENT: &str = "shared\n";
const OURS_CONTENT: &str = "ours\n";
const THEIRS_CONTENT: &str = "theirs\n";
const MERGED_CONTENT: &[u8] = b"merged\n";
const FILTERED_CONTENT: &[u8] = b"ours\r\n";
const ATTRIBUTES: &str = "conflict.txt text eol=crlf\n";
const ENCODED_ATTRIBUTES: &str = "conflict.txt filter=swap working-tree-encoding=UTF-16LE-BOM\n";
const UPPERCASE: &str = "LC_ALL=C tr a-z A-Z";
const LOWERCASE: &str = "LC_ALL=C tr A-Z a-z";
const NESTED_CONFLICT_FILE: &str = "nested/conflict.txt";
const SYMLINK_TARGET: &str = "target.txt";
const SYMLINK_MODE: u32 = 0o120000;
const OURS_STAGE: i32 = 2;
const CONTEXT_INITIAL: &str = "top\nshared\nbottom\n";
const CONTEXT_OURS: &str = "top\nours\nbottom\n";
const CONTEXT_THEIRS: &str = "top\ntheirs\nbottom\n";
const BASE_CONFLICT: &[u8] =
    b"<<<<<<< ours\nours\n||||||| base\nshared\n=======\ntheirs\n>>>>>>> theirs\n";
const CHANGED_ON_DISK_CASES: [(&str, &[u8]); 5] = [
    (
        "changed-theirs",
        b"<<<<<<< ours\nours\n||||||| base\nshared\n=======\nedited\n>>>>>>> theirs\n",
    ),
    (
        "changed-base",
        b"<<<<<<< ours\nours\n||||||| base\nedited\n=======\ntheirs\n>>>>>>> theirs\n",
    ),
    (
        "changed-marker",
        b"<<<<<<< ours\nours\n||||||| base\nshared\n=======\ntheirs\n>>>>>>> edited\n",
    ),
    (
        "changed-line-ending",
        b"<<<<<<< ours\nours\n||||||| base\nshared\n=======\ntheirs\r\n>>>>>>> theirs\n",
    ),
    (
        "changed-non-utf8",
        b"<<<<<<< ours\nours\n||||||| base\nshared\n=======\n\xff\n>>>>>>> theirs\n",
    ),
];
const SWAPPED_ADMIN_INDEX: &[u8] = b"substituted index";
const SWAP_WORKTREE_NAME: &str = "swap-conflict";

#[test]
fn conflict_agent_bundle_seals_only_the_paused_conflict_set() {
    let fixture = build_fixture("agent-bundle");
    let path = fixture.path.to_str().expect("repository path");
    let conflicts = git_engine::get_merge_conflicts(path).expect("conflicts");
    assert_eq!(conflicts.len(), EXPECTED_CONFLICT_COUNT);
    let node = ConflictAgentNodeIdentity {
        stack_id: StackId::new("stack-a".to_owned()),
        operation_id: StackOperationId::new("operation-a".to_owned()),
        branch_name: "feature/a".to_owned(),
    };
    let expected = vec![CONFLICT_FILE.to_owned()];
    let bundle = git_engine::seal_conflict_agent_bundle(node.clone(), &expected, conflicts.clone())
        .expect("sealed bundle");
    assert_eq!(bundle.paths().len(), EXPECTED_CONFLICT_COUNT);
    assert_eq!(bundle.paths()[0].path, CONFLICT_FILE);
    assert!(bundle.paths()[0].stages.ours.is_some());
    assert!(matches!(
        git_engine::seal_conflict_agent_bundle(node, &[SECOND_CONFLICT_FILE.to_owned()], conflicts),
        Err(Error::ConflictAgentRefused {
            reason: shared_errors::ConflictAgentRefusal::Unavailable
        })
    ));
}

struct Fixture {
    path: PathBuf,
    repo: Repository,
    conflict_path: String,
    outside_paths: Vec<PathBuf>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
        for path in &self.outside_paths {
            let _ = std::fs::remove_dir_all(path);
        }
    }
}

fn scratch_repo_path(name: &str) -> PathBuf {
    let mut path = std::env::temp_dir();
    path.push(format!("ngg-git-engine-test-conflicts-{name}-{}", process::id()));
    path
}

fn commit(
    repo: &Repository,
    update_ref: Option<&str>,
    message: &str,
    parent: &git2::Commit<'_>,
) -> Oid {
    commit_staged_to(repo, update_ref, &[parent.id()], message, &test_signature())
}

fn build_fixture(name: &str) -> Fixture {
    build_fixture_with_conflict_path(name, CONFLICT_FILE)
}

fn build_fixture_with_conflict_path(name: &str, conflict_path: &str) -> Fixture {
    build_fixture_with_contents(name, conflict_path, INITIAL_CONTENT, OURS_CONTENT, THEIRS_CONTENT)
}

fn build_fixture_with_contents(
    name: &str,
    conflict_path: &str,
    initial: &str,
    ours_content: &str,
    theirs_content: &str,
) -> Fixture {
    let path = scratch_repo_path(name);
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).expect("scratch dir must be creatable");
    let repo = Repository::init(&path).expect("repository must be initializable");

    write_file(&path, conflict_path, initial);
    stage(&repo, conflict_path);
    let signature = test_signature();
    let mut index = repo.index().expect("index must be readable");
    let base_tree_oid = index.write_tree().expect("tree must be writable from index");
    let base_tree = repo.find_tree(base_tree_oid).expect("base tree must be findable");
    let base_oid = repo
        .commit(Some("HEAD"), &signature, &signature, "base", &base_tree, &[])
        .expect("base commit must succeed");
    let base = repo.find_commit(base_oid).expect("base commit must be findable");

    write_file(&path, conflict_path, ours_content);
    stage(&repo, conflict_path);
    commit(&repo, Some("HEAD"), "ours", &base);
    let ours =
        repo.head().expect("HEAD must be readable").peel_to_commit().expect("HEAD must peel");

    write_file(&path, conflict_path, theirs_content);
    stage(&repo, conflict_path);
    let theirs_oid = commit(&repo, Some("refs/heads/theirs"), "theirs", &base);
    let theirs = repo.find_commit(theirs_oid).expect("their commit must be findable");

    let mut checkout = CheckoutBuilder::new();
    checkout.force();
    repo.checkout_tree(ours.as_object(), Some(&mut checkout)).expect("ours must checkout");
    let annotated =
        repo.find_annotated_commit(theirs.id()).expect("their commit must be annotatable");
    repo.merge(&[&annotated], None, None).expect("merge must produce a conflict");

    drop(annotated);
    drop(theirs);
    drop(ours);
    drop(base);
    drop(base_tree);

    Fixture { path, repo, conflict_path: conflict_path.to_string(), outside_paths: Vec::new() }
}

fn create_outside_path(fixture: &mut Fixture, name: &str) -> PathBuf {
    let path = scratch_repo_path(&format!("{name}-outside"));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).expect("outside scratch dir must be creatable");
    fixture.outside_paths.push(path.clone());
    path
}

fn conflict_marker_content() -> String {
    format!("<<<<<<< ours\n{OURS_CONTENT}=======\n{THEIRS_CONTENT}>>>>>>> theirs\n")
}

fn build_two_conflict_fixture(name: &str) -> Fixture {
    build_two_conflict_fixture_with_ours(name, OURS_CONTENT)
}

fn build_two_conflict_fixture_with_ours(name: &str, first_ours: &str) -> Fixture {
    let path = scratch_repo_path(name);
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).expect("scratch dir must be creatable");
    let repo = Repository::init(&path).expect("repository must be initializable");

    for file_name in [CONFLICT_FILE, SECOND_CONFLICT_FILE] {
        write_file(&path, file_name, INITIAL_CONTENT);
        stage(&repo, file_name);
    }
    let signature = test_signature();
    let mut index = repo.index().expect("index must be readable");
    let base_tree_oid = index.write_tree().expect("tree must be writable from index");
    let base_tree = repo.find_tree(base_tree_oid).expect("base tree must be findable");
    let base_oid = repo
        .commit(Some("HEAD"), &signature, &signature, "base", &base_tree, &[])
        .expect("base commit must succeed");
    let base = repo.find_commit(base_oid).expect("base commit must be findable");

    for file_name in [CONFLICT_FILE, SECOND_CONFLICT_FILE] {
        let content = if file_name == CONFLICT_FILE { first_ours } else { OURS_CONTENT };
        write_file(&path, file_name, content);
        stage(&repo, file_name);
    }
    commit(&repo, Some("HEAD"), "ours", &base);
    let ours =
        repo.head().expect("HEAD must be readable").peel_to_commit().expect("HEAD must peel");

    for file_name in [CONFLICT_FILE, SECOND_CONFLICT_FILE] {
        write_file(&path, file_name, THEIRS_CONTENT);
        stage(&repo, file_name);
    }
    let theirs_oid = commit(&repo, Some("refs/heads/theirs"), "theirs", &base);
    let theirs = repo.find_commit(theirs_oid).expect("their commit must be findable");

    let mut checkout = CheckoutBuilder::new();
    checkout.force();
    repo.checkout_tree(ours.as_object(), Some(&mut checkout)).expect("ours must checkout");
    let annotated =
        repo.find_annotated_commit(theirs.id()).expect("their commit must be annotatable");
    repo.merge(&[&annotated], None, None).expect("merge must produce conflicts");

    drop(annotated);
    drop(theirs);
    drop(ours);
    drop(base);
    drop(base_tree);

    Fixture { path, repo, conflict_path: CONFLICT_FILE.to_string(), outside_paths: Vec::new() }
}

fn repo_path(fixture: &Fixture) -> &str {
    fixture.path.to_str().expect("scratch path must be valid UTF-8")
}

fn single_conflict(fixture: &Fixture) -> shared_types::MergeConflict {
    let conflicts =
        git_engine::get_merge_conflicts(repo_path(fixture)).expect("conflicts must enumerate");
    let population = conflicts.len();
    assert!(population >= 1, "expected at least one conflict, got {population}");
    assert_eq!(population, EXPECTED_CONFLICT_COUNT, "unexpected conflict count");
    let conflict = conflicts.into_iter().next().expect("fixture conflict must be present");
    assert_eq!(conflict.path, fixture.conflict_path, "fixture conflict path must match");
    conflict
}

fn assert_resolved(fixture: &Fixture, expected_content: &[u8]) {
    let mut index = fixture.repo.index().expect("index must be readable");
    index.read(true).expect("index must reload from disk");
    assert!(!index.has_conflicts(), "resolution must clear index conflict stages");

    let content = std::fs::read(fixture.path.join(&fixture.conflict_path))
        .expect("resolved file must be readable");
    assert_eq!(content, expected_content, "resolution must update the working file");
}

fn assert_listed_as_unreadable(fixture: &Fixture) {
    let conflict = single_conflict(fixture);
    assert!(
        matches!(conflict.sides_only, Some(shared_types::ConflictSidesOnly::Unreadable { .. })),
        "{conflict:?}"
    );
    assert!(conflict.ours.expect("ours stage").content.is_empty(), "nothing may be read");
}

#[test]
fn get_merge_conflicts_exposes_all_three_stages_and_hunks() {
    let fixture = build_fixture("enumerate");
    let conflict = single_conflict(&fixture);

    assert_eq!(conflict.path, CONFLICT_FILE);
    assert_eq!(conflict.side_labels[1].as_deref(), Some("theirs"));
    assert_eq!(conflict.ancestor.expect("ancestor must exist").content, INITIAL_CONTENT.as_bytes());
    assert_eq!(conflict.ours.expect("ours must exist").content, OURS_CONTENT.as_bytes());
    assert_eq!(conflict.theirs.expect("theirs must exist").content, THEIRS_CONTENT.as_bytes());

    let hunk_population = conflict.hunks.len();
    assert!(hunk_population >= 1, "expected at least one conflict hunk, got {hunk_population}");
    assert_eq!(hunk_population, EXPECTED_HUNK_COUNT, "unexpected conflict hunk count");
    let hunk = conflict.hunks.into_iter().next().expect("fixture hunk must be present");
    assert_eq!(hunk.ancestor, None, "normal merge conflicts omit a diff3 ancestor hunk");
    assert_eq!(hunk.ours, OURS_CONTENT.as_bytes());
    assert_eq!(hunk.theirs, THEIRS_CONTENT.as_bytes());
    assert_eq!((hunk.ours_start, hunk.ours_end), (0, 1));
    assert_eq!((hunk.theirs_start, hunk.theirs_end), (0, 1));
}

#[test]
fn hunks_stay_verified_across_crlf_checkouts_and_a_missing_final_newline() {
    let cases = [
        ("crlf-checkout", "a\nb\nc\n", "a\nours\nc\n", "a\ntheirs\nc\n", "\r\n"),
        ("no-final-newline", "a\nb", "a\nours", "a\ntheirs", "\n"),
    ];
    for (name, initial, ours, theirs, line_end) in cases {
        let fixture = build_fixture_with_contents(name, CONFLICT_FILE, initial, ours, theirs);
        let path = fixture.path.join(CONFLICT_FILE);
        let merged = std::fs::read_to_string(&path).expect("merged file");
        std::fs::write(&path, merged.replace('\n', line_end)).expect("rewrite merged file");

        let conflict = single_conflict(&fixture);

        assert!(conflict.editor.is_some(), "{name}: the hunks must be verified");
        assert_eq!(conflict.hunks.len(), EXPECTED_HUNK_COUNT, "{name}");
        let hunk = &conflict.hunks[0];
        assert_eq!((hunk.ours_start, hunk.ours_end), (1, 2), "{name}");
        assert_eq!((hunk.theirs_start, hunk.theirs_end), (1, 2), "{name}");
    }
}

#[test]
fn get_merge_conflicts_does_not_read_through_a_parent_symlink() {
    let mut fixture = build_fixture_with_conflict_path("parent-symlink", NESTED_CONFLICT_FILE);
    let outside_path = create_outside_path(&mut fixture, "parent-symlink");
    write_file(&outside_path, CONFLICT_FILE, conflict_marker_content());
    std::fs::remove_dir_all(fixture.path.join("nested"))
        .expect("fixture conflict parent directory must be removable");
    symlink(&outside_path, fixture.path.join("nested"))
        .expect("fixture conflict parent symlink must be creatable");

    assert_listed_as_unreadable(&fixture);
}

fn resolve_started_merge(name: &str, choice: ConflictResolutionChoice, expected_content: &[u8]) {
    let fixture = build_fixture(name);
    fixture
        .repo
        .config()
        .expect("repository config must be readable")
        .set_str("user.name", "Test Author")
        .expect("merge author must be configured");
    fixture
        .repo
        .config()
        .expect("repository config must be readable")
        .set_str("user.email", "author@example.test")
        .expect("merge email must be configured");
    git_engine::abort_merge(repo_path(&fixture), git_engine::GitEnvironmentPolicy::ScrubInherited)
        .expect("fixture merge must be aborted");
    let outcome = git_engine::start_merge(
        repo_path(&fixture),
        "theirs",
        false,
        None,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .expect("merge start must pause on the content conflict");
    assert!(matches!(outcome.status, git_engine::MergeStatus::Conflicted));

    let conflicts = git_engine::get_merge_conflicts(repo_path(&fixture))
        .expect("paused merge conflict must be listed");
    let conflict_population = conflicts.len();
    assert!(conflict_population >= 1, "expected a listed conflict, got {conflict_population}");
    assert_eq!(conflict_population, EXPECTED_CONFLICT_COUNT);
    let conflict = conflicts.into_iter().next().expect("listed conflict must exist");
    let resolutions =
        vec![ConflictResolution { workdir_oid: conflict.workdir_oid, path: conflict.path, choice }];
    git_engine::resolve_merge_conflicts(repo_path(&fixture), &resolutions)
        .expect("listed conflict must resolve");
    assert_resolved(&fixture, expected_content);

    let outcome = git_engine::continue_merge(
        repo_path(&fixture),
        None,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .expect("resolved merge must continue");
    assert!(matches!(outcome.status, git_engine::MergeStatus::Merged));
    assert_eq!(fixture.repo.state(), git2::RepositoryState::Clean);
}

#[test]
fn resolve_started_merge_accepts_ours_and_continues() {
    resolve_started_merge(
        "started-merge-ours",
        ConflictResolutionChoice::Ours,
        OURS_CONTENT.as_bytes(),
    );
}

#[test]
fn resolve_started_merge_accepts_theirs_and_continues() {
    resolve_started_merge(
        "started-merge-theirs",
        ConflictResolutionChoice::Theirs,
        THEIRS_CONTENT.as_bytes(),
    );
}

#[test]
fn resolve_merge_conflicts_applies_worktree_filters() {
    let fixture = build_fixture("worktree-filters");
    std::fs::write(fixture.path.join(".gitattributes"), ATTRIBUTES)
        .expect("attributes must be writable");
    let conflict = single_conflict(&fixture);
    let resolutions = vec![ConflictResolution {
        workdir_oid: conflict.workdir_oid,
        path: conflict.path,
        choice: ConflictResolutionChoice::Ours,
    }];

    git_engine::resolve_merge_conflicts(repo_path(&fixture), &resolutions)
        .expect("filtered resolution must succeed");

    assert_resolved(&fixture, FILTERED_CONTENT);
    let index = fixture.repo.index().expect("index must be readable");
    let entry = index.get_path(Path::new(CONFLICT_FILE), 0).expect("resolved path must be staged");
    let blob = fixture.repo.find_blob(entry.id).expect("resolved blob must exist");
    assert_eq!(blob.content(), OURS_CONTENT.as_bytes(), "index must retain canonical content");
}

#[test]
fn resolve_merge_conflicts_accepts_supplied_merged_content() {
    let fixture = build_fixture("merged");
    let conflict = single_conflict(&fixture);
    let resolutions = vec![ConflictResolution {
        workdir_oid: conflict.workdir_oid,
        path: conflict.path,
        choice: ConflictResolutionChoice::Merged { content: MERGED_CONTENT.to_vec() },
    }];

    git_engine::resolve_merge_conflicts(repo_path(&fixture), &resolutions)
        .expect("merged resolution must succeed");

    assert_resolved(&fixture, MERGED_CONTENT);
}

#[test]
fn missing_conflict_path_can_be_listed_and_restored() {
    let fixture = build_fixture("missing-path");
    std::fs::remove_file(fixture.path.join(CONFLICT_FILE))
        .expect("conflicted worktree path must be removable");

    let conflict = single_conflict(&fixture);
    assert!(conflict.hunks.is_empty(), "missing path has no worktree hunks");
    let resolutions = vec![ConflictResolution {
        workdir_oid: conflict.workdir_oid,
        path: conflict.path,
        choice: ConflictResolutionChoice::Ours,
    }];
    git_engine::resolve_merge_conflicts(repo_path(&fixture), &resolutions)
        .expect("missing path must be restorable from the index stage");

    assert_resolved(&fixture, OURS_CONTENT.as_bytes());
}

#[test]
fn deleted_conflict_side_can_be_listed_and_resolved() {
    let fixture = build_fixture("deleted-side");
    let mut index = fixture.repo.index().expect("index must be readable");
    index.remove(Path::new(CONFLICT_FILE), OURS_STAGE).expect("ours stage must be removable");
    index.write().expect("conflicted index must be writable");

    let conflict = single_conflict(&fixture);
    assert!(conflict.ours.is_none(), "ours stage must represent deletion");
    let resolutions = vec![ConflictResolution {
        workdir_oid: conflict.workdir_oid,
        path: conflict.path,
        choice: ConflictResolutionChoice::Ours,
    }];
    git_engine::resolve_merge_conflicts(repo_path(&fixture), &resolutions)
        .expect("deleted side must resolve by removing the path");

    let mut index = fixture.repo.index().expect("index must be readable");
    index.read(true).expect("index must reload from disk");
    assert!(!index.has_conflicts(), "resolution must clear conflict stages");
    assert!(index.get_path(Path::new(CONFLICT_FILE), 0).is_none());
    assert!(
        !fixture.path.join(CONFLICT_FILE).exists(),
        "deleted side must remove the worktree path"
    );
}

#[test]
fn symlink_conflict_path_can_be_listed_and_resolved() {
    let fixture = build_fixture("symlink-path");
    let mut index = fixture.repo.index().expect("index must be readable");
    let mut entry = index
        .get_path(Path::new(CONFLICT_FILE), OURS_STAGE)
        .expect("conflict must have an ours stage");
    entry.mode = SYMLINK_MODE;
    entry.id = fixture.repo.blob(SYMLINK_TARGET.as_bytes()).expect("link blob must be writable");
    index.add(&entry).expect("symlink stage must be writable");
    index.write().expect("conflicted index must be writable");
    std::fs::remove_file(fixture.path.join(CONFLICT_FILE))
        .expect("conflicted worktree path must be removable");
    symlink(SYMLINK_TARGET, fixture.path.join(CONFLICT_FILE))
        .expect("conflicted symlink must be creatable");

    let conflict = single_conflict(&fixture);
    assert!(conflict.hunks.is_empty(), "symlink has no text conflict hunks");
    let resolutions = vec![ConflictResolution {
        workdir_oid: conflict.workdir_oid,
        path: conflict.path,
        choice: ConflictResolutionChoice::Ours,
    }];
    git_engine::resolve_merge_conflicts(repo_path(&fixture), &resolutions)
        .expect("symlink stage must resolve");

    let mut index = fixture.repo.index().expect("index must be readable");
    index.read(true).expect("index must reload from disk");
    assert!(!index.has_conflicts(), "resolution must clear conflict stages");
    let entry = index.get_path(Path::new(CONFLICT_FILE), 0).expect("symlink must be staged");
    assert_eq!(entry.mode, SYMLINK_MODE);
    assert_eq!(
        std::fs::read_link(fixture.path.join(CONFLICT_FILE)).expect("symlink must be readable"),
        Path::new(SYMLINK_TARGET)
    );
}

#[test]
fn resolving_regular_conflict_does_not_modify_outside_hardlink() {
    let mut fixture = build_fixture("outside-hardlink");
    let outside = create_outside_path(&mut fixture, "outside-hardlink");
    let outside_file = outside.join(CONFLICT_FILE);
    std::fs::write(&outside_file, INITIAL_CONTENT).expect("outside file must be writable");
    std::fs::remove_file(fixture.path.join(CONFLICT_FILE))
        .expect("conflict file must be removable");
    std::fs::hard_link(&outside_file, fixture.path.join(CONFLICT_FILE))
        .expect("outside hardlink must be creatable");

    let conflict = single_conflict(&fixture);
    let resolutions = vec![ConflictResolution {
        workdir_oid: conflict.workdir_oid,
        path: conflict.path,
        choice: ConflictResolutionChoice::Ours,
    }];
    git_engine::resolve_merge_conflicts(repo_path(&fixture), &resolutions)
        .expect("conflict must resolve without changing the outside inode");

    assert_resolved(&fixture, OURS_CONTENT.as_bytes());
    assert_eq!(
        std::fs::read(outside_file).expect("outside file must remain readable"),
        INITIAL_CONTENT.as_bytes()
    );
}

#[test]
fn resolving_index_symlink_does_not_write_through_outside_target() {
    let mut fixture = build_fixture("outside-symlink-target");
    let outside = create_outside_path(&mut fixture, "outside-symlink-target");
    let outside_file = outside.join(CONFLICT_FILE);
    std::fs::write(&outside_file, INITIAL_CONTENT).expect("outside file must be writable");
    let mut index = fixture.repo.index().expect("index must be readable");
    let mut entry = index
        .get_path(Path::new(CONFLICT_FILE), OURS_STAGE)
        .expect("conflict must have an ours stage");
    let target = outside_file.to_str().expect("outside path must be UTF-8");
    entry.mode = SYMLINK_MODE;
    entry.id = fixture.repo.blob(target.as_bytes()).expect("link blob must be writable");
    index.add(&entry).expect("symlink stage must be writable");
    index.write().expect("conflicted index must be writable");
    std::fs::remove_file(fixture.path.join(CONFLICT_FILE))
        .expect("conflict file must be removable");
    symlink(&outside_file, fixture.path.join(CONFLICT_FILE))
        .expect("conflicted symlink must be creatable");

    let conflict = single_conflict(&fixture);
    assert!(conflict.hunks.is_empty());
    let resolutions = vec![ConflictResolution {
        workdir_oid: conflict.workdir_oid,
        path: conflict.path,
        choice: ConflictResolutionChoice::Ours,
    }];
    git_engine::resolve_merge_conflicts(repo_path(&fixture), &resolutions)
        .expect("index symlink must resolve without writing through its target");

    let resolved = fixture.path.join(CONFLICT_FILE);
    assert_eq!(std::fs::read_link(resolved).expect("resolved link must exist"), outside_file);
    assert_eq!(
        std::fs::read(&outside_file).expect("outside file must remain readable"),
        INITIAL_CONTENT.as_bytes()
    );
}

#[test]
fn resolving_deleted_stage_removes_worktree_symlink_without_following_it() {
    let mut fixture = build_fixture("deleted-stage-replaced-symlink");
    let mut index = fixture.repo.index().expect("index must be readable");
    index.remove(Path::new(CONFLICT_FILE), OURS_STAGE).expect("ours stage must be removable");
    index.write().expect("conflicted index must be writable");
    let outside = create_outside_path(&mut fixture, "deleted-stage-replaced-symlink");
    let outside_file = outside.join(CONFLICT_FILE);
    std::fs::write(&outside_file, INITIAL_CONTENT).expect("outside file must be writable");
    std::fs::remove_file(fixture.path.join(CONFLICT_FILE))
        .expect("conflicted worktree path must be removable");
    symlink(&outside_file, fixture.path.join(CONFLICT_FILE))
        .expect("replacement symlink must be creatable");
    let conflict = single_conflict(&fixture);

    let resolutions = vec![ConflictResolution {
        workdir_oid: conflict.workdir_oid,
        path: conflict.path,
        choice: ConflictResolutionChoice::Ours,
    }];
    git_engine::resolve_merge_conflicts(repo_path(&fixture), &resolutions)
        .expect("deleted stage must remove the worktree symlink");

    let mut index = fixture.repo.index().expect("index must be readable");
    index.read(true).expect("index must reload from disk");
    assert!(!index.has_conflicts(), "resolution must clear conflict stages");
    assert!(index.get_path(Path::new(CONFLICT_FILE), 0).is_none());
    assert!(
        matches!(
            std::fs::symlink_metadata(fixture.path.join(CONFLICT_FILE)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound
        ),
        "deleted side must remove the symlink"
    );
    assert_eq!(
        std::fs::read(&outside_file).expect("outside file must remain readable"),
        INITIAL_CONTENT.as_bytes()
    );
}

#[test]
fn resolve_merge_conflicts_rejects_traversal_absolute_and_nul_paths() {
    let fixture = build_fixture_with_conflict_path("invalid-paths", NESTED_CONFLICT_FILE);
    let rejected_paths = [
        format!("../{}", fixture.conflict_path),
        fixture.path.join("absolute.txt").to_string_lossy().into_owned(),
        format!("{}\0", fixture.conflict_path),
    ];
    let rejected_population = rejected_paths
        .iter()
        .filter(|path| {
            Path::new(path).is_absolute() || path.contains('\0') || path.starts_with("../")
        })
        .count();
    let fixture_component_population = Path::new(&fixture.conflict_path).components().count();
    assert!(
        rejected_population > fixture_component_population,
        "expected rejected inputs beyond fixture path components: {rejected_population} <= {fixture_component_population}"
    );

    for path in rejected_paths {
        let resolutions = vec![ConflictResolution {
            workdir_oid: None,
            path,
            choice: ConflictResolutionChoice::Ours,
        }];
        let err = git_engine::resolve_merge_conflicts(repo_path(&fixture), &resolutions)
            .expect_err("invalid conflict path must be rejected");

        assert!(matches!(err, shared_errors::Error::Validation { .. }));
    }
}

#[test]
fn resolve_merge_conflicts_leaves_index_conflicted_when_staging_fails() {
    let fixture = build_two_conflict_fixture("atomic-staging-failure");
    const OVERSIZED_SYMLINK_TARGET_LENGTH: usize = 8192;
    let mut index = fixture.repo.index().expect("index must be readable");
    let mut entry = index
        .get_path(Path::new(SECOND_CONFLICT_FILE), OURS_STAGE)
        .expect("second conflict must have an ours entry");
    entry.id = fixture
        .repo
        .blob(&vec![b'x'; OVERSIZED_SYMLINK_TARGET_LENGTH])
        .expect("oversized symlink blob must be writable");
    entry.mode = SYMLINK_MODE;
    index.add(&entry).expect("ours entry must be replaceable");
    index.write().expect("conflicted index must be writable");
    let index_path = fixture.repo.path().join("index");
    let original_index = std::fs::read(&index_path).expect("index must be readable");

    let conflicts =
        git_engine::get_merge_conflicts(repo_path(&fixture)).expect("conflicts must enumerate");
    let resolutions = [CONFLICT_FILE, SECOND_CONFLICT_FILE].map(|path| ConflictResolution {
        path: path.to_owned(),
        choice: ConflictResolutionChoice::Ours,
        workdir_oid: conflicts
            .iter()
            .find(|conflict| conflict.path == path)
            .expect("listed conflict")
            .workdir_oid
            .clone(),
    });

    let error = git_engine::resolve_merge_conflicts(repo_path(&fixture), &resolutions)
        .expect_err("staging must reject a symlink target longer than the OS limit");
    assert!(matches!(error, shared_errors::Error::Conflict { .. }));

    let index = fixture.repo.index().expect("index must be readable after failure");
    let conflicts = index
        .conflicts()
        .expect("conflicts must enumerate")
        .collect::<Result<Vec<_>, _>>()
        .expect("conflict entries must be valid");
    assert_eq!(conflicts.len(), 2, "both conflicts must remain in the index");
    assert_eq!(std::fs::read(index_path).expect("index must remain readable"), original_index);
}

#[test]
fn conflict_resolution_refuses_replaced_admin_directory() {
    run_conflict_directory_swap(true);
}

#[test]
fn conflict_resolution_refuses_replaced_worktree_directory() {
    run_conflict_directory_swap(false);
}

fn run_conflict_directory_swap(swap_admin: bool) {
    let name = if swap_admin { "admin-directory-swap" } else { "worktree-directory-swap" };
    let mut fixture = build_fixture(name);
    let outside = create_outside_path(&mut fixture, name);
    let linked_path = outside.join("linked");
    let branch = fixture.repo.find_reference("refs/heads/theirs").expect("theirs branch");
    let mut options = WorktreeAddOptions::new();
    options.reference(Some(&branch));
    fixture
        .repo
        .worktree(SWAP_WORKTREE_NAME, &linked_path, Some(&options))
        .expect("linked worktree");
    let linked = Repository::open(&linked_path).expect("linked repository");
    let ours = fixture.repo.head().expect("main head").target().expect("main commit");
    let annotated = linked.find_annotated_commit(ours).expect("ours annotated commit");
    linked.merge(&[&annotated], None, None).expect("linked merge conflict");
    let index = linked.index().expect("linked index");
    let population = index.conflicts().expect("conflict iterator").count();
    assert!(population >= EXPECTED_CONFLICT_COUNT);
    assert_eq!(population, EXPECTED_CONFLICT_COUNT);

    let admin = fixture.repo.path().join("worktrees").join(SWAP_WORKTREE_NAME);
    let swapped_path = if swap_admin { admin.clone() } else { linked_path.clone() };
    let saved_path = outside.join("original");
    let pin = std::fs::File::open(&linked_path).expect("linked pin");
    std::fs::rename(&swapped_path, &saved_path).expect("move admitted directory");
    std::fs::create_dir(&swapped_path).expect("replacement directory");
    if swap_admin {
        std::fs::write(admin.join("index"), SWAPPED_ADMIN_INDEX).expect("replacement index");
    } else {
        std::fs::write(linked_path.join(CONFLICT_FILE), b"substituted worktree")
            .expect("replacement worktree file");
    }
    let resolutions = [ConflictResolution {
        workdir_oid: None,
        path: CONFLICT_FILE.to_owned(),
        choice: ConflictResolutionChoice::Merged { content: MERGED_CONTENT.to_vec() },
    }];
    let error = git_engine::resolve_merge_conflicts_pinned(
        linked_path.to_str().expect("linked path UTF-8"),
        &pin,
        &resolutions,
    )
    .expect_err("directory swap must fail closed");
    assert!(
        matches!(
            &error,
            Error::Validation { .. }
                | Error::Repo { .. }
                | Error::RepositoryPathUnavailable { .. }
                | Error::RepositoryNotFound { .. }
        ),
        "{error:?}"
    );
    assert!(swapped_path.is_dir());
    if swap_admin {
        assert_eq!(
            std::fs::read(admin.join("index")).expect("substituted index"),
            SWAPPED_ADMIN_INDEX
        );
    } else {
        assert_eq!(
            std::fs::read(linked_path.join(CONFLICT_FILE)).expect("substituted worktree file"),
            b"substituted worktree"
        );
    }
}

#[test]
fn compose_conflict_both_preserves_context_lines_outside_the_hunk() {
    let fixture = build_fixture_with_contents(
        "compose-both-context",
        CONFLICT_FILE,
        CONTEXT_INITIAL,
        CONTEXT_OURS,
        CONTEXT_THEIRS,
    );
    let conflict = single_conflict(&fixture);

    let ours_first =
        git_engine::compose_conflict_both(&conflict, true).expect("editable conflict composes");
    assert_eq!(ours_first, b"top\nours\ntheirs\nbottom\n");

    let theirs_first =
        git_engine::compose_conflict_both(&conflict, false).expect("editable conflict composes");
    assert_eq!(theirs_first, b"top\ntheirs\nours\nbottom\n");
}

fn choose_ours(fixture: &Fixture, workdir_oid: Option<String>) -> Result<(), Error> {
    git_engine::resolve_merge_conflicts(
        repo_path(fixture),
        &[ConflictResolution {
            path: fixture.conflict_path.clone(),
            choice: ConflictResolutionChoice::Ours,
            workdir_oid,
        }],
    )
}

fn assert_refused_untouched(fixture: &Fixture, workdir_oid: Option<String>, on_disk: &[u8]) {
    let error = choose_ours(fixture, workdir_oid).expect_err("the resolution must be refused");
    assert!(matches!(error, Error::Conflict { .. }), "unexpected error variant: {error:?}");
    let file = fixture.path.join(&fixture.conflict_path);
    assert_eq!(std::fs::read(file).expect("conflicted file"), on_disk);
    single_conflict(fixture);
}

#[test]
fn a_conflict_file_changed_on_disk_refuses_the_resolution() {
    for (name, changed) in CHANGED_ON_DISK_CASES {
        let fixture = build_fixture(name);
        for (listed, on_disk) in [(BASE_CONFLICT, changed), (changed, BASE_CONFLICT)] {
            write_file(&fixture.path, &fixture.conflict_path, listed);
            let stale = single_conflict(&fixture).workdir_oid;
            assert!(stale.is_some(), "{name}: a listed file must carry its hash");
            write_file(&fixture.path, &fixture.conflict_path, on_disk);
            assert_refused_untouched(&fixture, stale, on_disk);
        }
        let listed_again = single_conflict(&fixture).workdir_oid;
        choose_ours(&fixture, listed_again).expect("the listed file must resolve");
        assert_resolved(&fixture, OURS_CONTENT.as_bytes());
    }
}

#[test]
fn a_non_utf8_change_or_a_missing_hash_refuses_the_resolution() {
    let fixture = build_fixture("non-utf8-or-missing-hash");
    write_file(&fixture.path, &fixture.conflict_path, b"\xff\n");
    let stale = single_conflict(&fixture).workdir_oid;
    write_file(&fixture.path, &fixture.conflict_path, b"\xfe\n");
    assert_refused_untouched(&fixture, stale, b"\xfe\n");
    assert_refused_untouched(&fixture, None, b"\xfe\n");
}

#[test]
fn saving_merged_content_refuses_an_opening_conflict_marker() {
    let fixture = build_fixture("merged-opening-marker");
    let conflict = single_conflict(&fixture);
    let original = std::fs::read(fixture.path.join(CONFLICT_FILE)).expect("original conflict");
    let error = git_engine::resolve_merge_conflicts(
        repo_path(&fixture),
        &[ConflictResolution {
            workdir_oid: conflict.workdir_oid,
            path: conflict.path,
            choice: ConflictResolutionChoice::Merged {
                content: b"<<<<<<< ours\nunfinished\n".to_vec(),
            },
        }],
    )
    .expect_err("unfinished content must be refused");
    assert!(matches!(error, Error::Conflict { .. }));
    assert_eq!(
        std::fs::read(fixture.path.join(CONFLICT_FILE)).expect("conflict left alone"),
        original
    );
    assert!(fixture.repo.index().expect("index").has_conflicts());
}

#[test]
fn saving_merged_content_accepts_ancestor_and_closing_marker_lines() {
    let fixture = build_fixture("merged-other-markers");
    let conflict = single_conflict(&fixture);
    let content = b"||||||| literal ancestor\n>>>>>>> literal closing line\n";
    git_engine::resolve_merge_conflicts(
        repo_path(&fixture),
        &[ConflictResolution {
            workdir_oid: conflict.workdir_oid,
            path: conflict.path,
            choice: ConflictResolutionChoice::Merged { content: content.to_vec() },
        }],
    )
    .expect("literal content must save");
    assert_resolved(&fixture, content);
}

#[test]
fn a_literal_opening_marker_limits_only_its_file_to_whole_side_resolution() {
    let ours = "<<<<<<< literal content\nours\n";
    let fixture = build_two_conflict_fixture_with_ours("literal-opening-marker", ours);
    let listed =
        git_engine::get_merge_conflicts(repo_path(&fixture)).expect("repository conflicts");
    assert_eq!(listed.len(), 2);
    let limited =
        listed.iter().find(|file| file.path == CONFLICT_FILE).expect("literal marker file");
    assert!(limited.editor.is_none());
    assert!(limited.hunks.is_empty());
    assert_eq!(limited.ours.as_ref().expect("literal ours").content, ours.as_bytes());
    assert!(limited.theirs.is_some());
    let other =
        listed.iter().find(|file| file.path == SECOND_CONFLICT_FILE).expect("other conflict");
    assert!(other.editor.is_some());
    assert_eq!(other.hunks.len(), EXPECTED_HUNK_COUNT);
    choose_ours(&fixture, limited.workdir_oid.clone()).expect("whole side must resolve");
    assert_eq!(
        std::fs::read(fixture.path.join(CONFLICT_FILE)).expect("whole side"),
        ours.as_bytes()
    );
    let remaining =
        git_engine::get_merge_conflicts(repo_path(&fixture)).expect("remaining conflict");
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].path, SECOND_CONFLICT_FILE);
}

fn filtered_fixture(name: &str, smudge: &str) -> Fixture {
    let fixture = build_fixture(name);
    let mut config = fixture.repo.config().expect("config must be readable");
    config.set_str("filter.swap.smudge", smudge).expect("smudge must be set");
    config.set_str("filter.swap.clean", LOWERCASE).expect("clean must be set");
    config.set_bool("filter.swap.required", true).expect("required must be set");
    write_file(&fixture.path, ".gitattributes", ENCODED_ATTRIBUTES);
    fixture
}

fn staged_content(fixture: &Fixture) -> Vec<u8> {
    let mut index = fixture.repo.index().expect("index must be readable");
    index.read(true).expect("index must reload");
    let entry = index.get_path(Path::new(CONFLICT_FILE), 0).expect("path must be staged");
    fixture.repo.find_blob(entry.id).expect("staged blob must exist").content().to_vec()
}

#[test]
fn resolving_a_filtered_and_encoded_conflict_matches_git() {
    let ours = filtered_fixture("filtered-ours", UPPERCASE);
    let stock = filtered_fixture("filtered-stock", UPPERCASE);
    let conflict = single_conflict(&ours);
    let resolutions = vec![ConflictResolution {
        workdir_oid: conflict.workdir_oid,
        path: conflict.path,
        choice: ConflictResolutionChoice::Theirs,
    }];

    git_engine::resolve_merge_conflicts(repo_path(&ours), &resolutions)
        .expect("filtered resolution must succeed");
    test_support::git(&stock.path, &["checkout", "--theirs", CONFLICT_FILE]);
    test_support::git(&stock.path, &["add", CONFLICT_FILE]);

    let written = std::fs::read(ours.path.join(CONFLICT_FILE)).expect("file must be readable");
    assert_eq!(written, std::fs::read(stock.path.join(CONFLICT_FILE)).expect("git file"));
    assert_ne!(written, THEIRS_CONTENT.as_bytes());
    assert_eq!(staged_content(&ours), staged_content(&stock));
}

#[test]
fn a_failing_required_smudge_filter_leaves_the_conflict_and_the_file() {
    let fixture = filtered_fixture("filtered-failing", "false");
    let conflict = single_conflict(&fixture);
    let before = std::fs::read(fixture.path.join(CONFLICT_FILE)).expect("file must be readable");
    let resolutions = vec![ConflictResolution {
        workdir_oid: conflict.workdir_oid,
        path: conflict.path,
        choice: ConflictResolutionChoice::Theirs,
    }];

    let outcome = git_engine::resolve_merge_conflicts(repo_path(&fixture), &resolutions);

    assert!(matches!(outcome, Err(Error::Conflict { .. })), "{outcome:?}");
    assert_eq!(std::fs::read(fixture.path.join(CONFLICT_FILE)).expect("file"), before);
    let mut index = fixture.repo.index().expect("index must be readable");
    index.read(true).expect("index must reload");
    assert!(index.has_conflicts());
}

#[test]
fn a_conflict_file_edited_while_the_filter_runs_keeps_the_edit() {
    let fixture = filtered_fixture("filtered-edited", "cat; echo edited > conflict.txt");
    let conflict = single_conflict(&fixture);
    let resolutions = vec![ConflictResolution {
        workdir_oid: conflict.workdir_oid,
        path: conflict.path,
        choice: ConflictResolutionChoice::Theirs,
    }];

    let outcome = git_engine::resolve_merge_conflicts(repo_path(&fixture), &resolutions);

    assert!(matches!(outcome, Err(Error::Conflict { .. })), "{outcome:?}");
    let written = std::fs::read(fixture.path.join(CONFLICT_FILE)).expect("file must be readable");
    assert_eq!(written, b"edited\n");
    let mut index = fixture.repo.index().expect("index must be readable");
    index.read(true).expect("index must reload");
    assert!(index.has_conflicts());
}

const LARGE_LINE: &str = "0123456789abcdef\n";
const LARGE_LINES: usize = 600_000;
const SUBMODULE_PATH: &str = "vendor";

#[test]
fn a_large_conflicted_file_is_listed_with_its_size_and_resolved_by_a_side() {
    let large = |first: &str| format!("{first}\n{}", LARGE_LINE.repeat(LARGE_LINES));
    let fixture = build_fixture_with_contents(
        "large",
        CONFLICT_FILE,
        &large("base"),
        &large("ours"),
        &large("theirs"),
    );

    let conflict = single_conflict(&fixture);
    assert!(
        matches!(conflict.sides_only, Some(shared_types::ConflictSidesOnly::Large { .. })),
        "{:?}",
        conflict.sides_only
    );
    git_engine::resolve_merge_conflicts(
        repo_path(&fixture),
        &[ConflictResolution {
            path: conflict.path,
            workdir_oid: conflict.workdir_oid,
            choice: ConflictResolutionChoice::Theirs,
        }],
    )
    .expect("a large conflict must resolve");

    assert_resolved(&fixture, large("theirs").as_bytes());
}

#[test]
fn a_submodule_conflict_offers_the_commit_of_either_side() {
    let fixture = build_fixture("submodule");
    let commits = [1u8, 2, 3].map(|byte| Oid::from_bytes(&[byte; 20]).expect("object id"));
    let mut index = fixture.repo.index().expect("index must be readable");
    let population = index.conflicts().expect("conflicts").count();
    assert!(population >= 1, "the fixture must be conflicted");
    let template = index
        .conflicts()
        .expect("conflicts")
        .next()
        .and_then(|conflict| conflict.expect("conflict").our)
        .expect("our stage");
    index.remove_path(Path::new(CONFLICT_FILE)).expect("conflict must be removable");
    for (position, id) in commits.iter().enumerate() {
        let stage = u16::try_from(position + 1).expect("stage");
        index
            .add(&git2::IndexEntry {
                ctime: template.ctime,
                mtime: template.mtime,
                dev: 0,
                ino: 0,
                mode: 0o160000,
                uid: 0,
                gid: 0,
                file_size: 0,
                id: *id,
                flags: stage << 12,
                flags_extended: 0,
                path: SUBMODULE_PATH.as_bytes().to_vec(),
            })
            .expect("gitlink stage");
    }
    index.write().expect("index must be writable");
    std::fs::create_dir_all(fixture.path.join(SUBMODULE_PATH)).expect("submodule directory");

    let conflicts =
        git_engine::get_merge_conflicts(repo_path(&fixture)).expect("conflicts must enumerate");
    let [conflict] = conflicts.as_slice() else {
        panic!("expected the submodule conflict, got {conflicts:?}");
    };
    assert!(
        matches!(conflict.sides_only, Some(shared_types::ConflictSidesOnly::Submodule)),
        "{conflict:?}"
    );
    git_engine::resolve_merge_conflicts(
        repo_path(&fixture),
        &[ConflictResolution {
            path: conflict.path.clone(),
            workdir_oid: conflict.workdir_oid.clone(),
            choice: ConflictResolutionChoice::Theirs,
        }],
    )
    .expect("a submodule conflict must resolve");

    let mut index = fixture.repo.index().expect("index must be readable");
    index.read(true).expect("index must reload");
    let entry = index.get_path(Path::new(SUBMODULE_PATH), 0).expect("resolved gitlink");
    assert_eq!(entry.id, commits[2]);
}

#[test]
fn a_large_side_that_cannot_be_filtered_leaves_the_other_files_unwritten() {
    let fixture = build_two_conflict_fixture("apply-all-or-nothing");
    let large = LARGE_LINE.repeat(LARGE_LINES);
    std::fs::write(fixture.path.join(SECOND_CONFLICT_FILE), &large).expect("large file");
    let mut config = fixture.repo.config().expect("config must be readable");
    config.set_str("filter.broken.smudge", "false").expect("smudge must be set");
    config.set_str("filter.broken.clean", "cat").expect("clean must be set");
    config.set_bool("filter.broken.required", true).expect("required must be set");
    write_file(&fixture.path, ".gitattributes", format!("{SECOND_CONFLICT_FILE} filter=broken\n"));
    let listed =
        git_engine::get_merge_conflicts(repo_path(&fixture)).expect("repository conflicts");
    assert_eq!(listed.len(), 2);
    let mut resolutions: Vec<ConflictResolution> = listed
        .into_iter()
        .map(|conflict| ConflictResolution {
            path: conflict.path,
            workdir_oid: conflict.workdir_oid,
            choice: ConflictResolutionChoice::Theirs,
        })
        .collect();
    resolutions.sort_by_key(|resolution| resolution.path != CONFLICT_FILE);
    let before = std::fs::read(fixture.path.join(CONFLICT_FILE)).expect("first file");

    let outcome = git_engine::resolve_merge_conflicts(repo_path(&fixture), &resolutions);

    assert!(outcome.is_err(), "{outcome:?}");
    assert_eq!(std::fs::read(fixture.path.join(CONFLICT_FILE)).expect("first file"), before);
}
