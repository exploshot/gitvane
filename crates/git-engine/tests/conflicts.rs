use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{self, Command};

use git2::{Oid, Repository, Signature, WorktreeAddOptions, build::CheckoutBuilder};
use rustix::{fs::Mode, process::umask};
use shared_errors::Error;
use shared_types::{
    ConflictAgentNodeIdentity, ConflictResolution, ConflictResolutionChoice, StackId,
    StackOperationId,
};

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
const IDENT_ATTRIBUTES: &str = "conflict.txt ident\n";
const IDENT_CONTENT: &[u8] = b"$Id$\n";
const NESTED_CONFLICT_FILE: &str = "nested/conflict.txt";
const SYMLINK_TARGET: &str = "target.txt";
const SYMLINK_MODE: u32 = 0o120000;
const OURS_STAGE: i32 = 2;
const EXECUTABLE_MODE: u32 = 0o100755;
const RESTRICTIVE_UMASK: rustix::fs::RawMode = 0o077;
const REGULAR_RESTRICTED_PERMISSIONS: u32 = 0o600;
const EXECUTABLE_RESTRICTED_PERMISSIONS: u32 = 0o700;
const UMASK_TEST_CHILD: &str = "GITVANE_CONFLICT_UMASK_TEST_CHILD";
const OVERSIZED_CONFLICT_BYTES: u64 = 8 * 1024 * 1024 + 1;
const OVERSIZED_CONFLICT_BLOB_BYTES: usize = 64 * 1024 * 1024 + 1;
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

fn test_signature() -> Signature<'static> {
    Signature::now("Test Author", "author@example.test").expect("signature must be constructible")
}

fn write_file(repo_path: &Path, conflict_path: &str, content: &str) {
    let path = repo_path.join(conflict_path);
    let parent = path.parent().expect("fixture file must have a parent directory");
    std::fs::create_dir_all(parent).expect("fixture parent directory must be creatable");
    std::fs::write(path, content).expect("fixture file must be writable");
}

fn write_named_file(repo_path: &Path, file_name: &str, content: &str) {
    let file_path = repo_path.join(file_name);
    if let Some(parent) = file_path.parent() {
        std::fs::create_dir_all(parent).expect("fixture directory must be creatable");
    }
    std::fs::write(file_path, content).expect("fixture file must be writable");
}

fn stage(repo: &Repository, conflict_path: &str) {
    let mut index = repo.index().expect("index must be readable");
    index.add_path(Path::new(conflict_path)).expect("path must be stageable");
    index.write().expect("index must be writable");
}

fn stage_named_file(repo: &Repository, file_name: &str) {
    let mut index = repo.index().expect("index must be readable");
    index.add_path(Path::new(file_name)).expect("path must be stageable");
    index.write().expect("index must be writable");
}

fn commit(
    repo: &Repository,
    update_ref: Option<&str>,
    message: &str,
    parent: &git2::Commit<'_>,
) -> Oid {
    let mut index = repo.index().expect("index must be readable");
    let tree_oid = index.write_tree().expect("tree must be writable from index");
    let tree = repo.find_tree(tree_oid).expect("written tree must be findable");
    let signature = test_signature();
    repo.commit(update_ref, &signature, &signature, message, &tree, &[parent])
        .expect("commit must succeed")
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
    let path = scratch_repo_path(name);
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).expect("scratch dir must be creatable");
    let repo = Repository::init(&path).expect("repository must be initializable");

    for file_name in [CONFLICT_FILE, SECOND_CONFLICT_FILE] {
        write_named_file(&path, file_name, INITIAL_CONTENT);
        stage_named_file(&repo, file_name);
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
        write_named_file(&path, file_name, OURS_CONTENT);
        stage_named_file(&repo, file_name);
    }
    commit(&repo, Some("HEAD"), "ours", &base);
    let ours =
        repo.head().expect("HEAD must be readable").peel_to_commit().expect("HEAD must peel");

    for file_name in [CONFLICT_FILE, SECOND_CONFLICT_FILE] {
        write_named_file(&path, file_name, THEIRS_CONTENT);
        stage_named_file(&repo, file_name);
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

#[test]
fn conflict_listing_refuses_blob_larger_than_return_budget() {
    let fixture = build_fixture("oversized-conflict-blob");
    let mut index = fixture.repo.index().expect("index must be readable");
    let conflict = index
        .conflicts()
        .expect("conflicts must enumerate")
        .next()
        .expect("fixture conflict must exist")
        .expect("fixture conflict must be readable");
    let mut ours = conflict.our.expect("ours stage must exist");
    ours.id = fixture
        .repo
        .blob(&vec![b'x'; OVERSIZED_CONFLICT_BLOB_BYTES])
        .expect("oversized blob must be writable");
    index.add(&ours).expect("oversized conflict stage must be writable");
    index.write().expect("index must be writable");

    let error = git_engine::get_merge_conflicts(repo_path(&fixture)).unwrap_err();
    assert!(
        matches!(error, Error::OutputLimitExceeded { operation: "get_merge_conflicts", .. }),
        "{error:?}"
    );
}

fn assert_resolved(fixture: &Fixture, expected_content: &[u8]) {
    let mut index = fixture.repo.index().expect("index must be readable");
    index.read(true).expect("index must reload from disk");
    assert!(!index.has_conflicts(), "resolution must clear index conflict stages");

    let content = std::fs::read(fixture.path.join(&fixture.conflict_path))
        .expect("resolved file must be readable");
    assert_eq!(content, expected_content, "resolution must update the working file");
}

fn assert_validation_rejection(fixture: &Fixture) {
    let err = git_engine::get_merge_conflicts(repo_path(fixture))
        .expect_err("unsafe conflict path must be rejected");
    assert!(matches!(err, shared_errors::Error::Validation { .. }));
}

#[test]
fn get_merge_conflicts_exposes_all_three_stages_and_hunks() {
    let fixture = build_fixture("enumerate");
    let conflict = single_conflict(&fixture);

    assert_eq!(conflict.path, CONFLICT_FILE);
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

fn auto_merged_insertion_fixture(name: &str) -> Fixture {
    build_fixture_with_contents(
        name,
        CONFLICT_FILE,
        "head\nspacer-a\nspacer-b\nspacer-c\nspacer-d\nspacer-e\nspacer-f\nspacer-g\nspacer-h\nspacer-i\nspacer-j\nspacer-k\nspacer-l\nshared\ntail\n",
        "head\nours-context\nspacer-a\nspacer-b\nspacer-c\nspacer-d\nspacer-e\nspacer-f\nspacer-g\nspacer-h\nspacer-i\nspacer-j\nspacer-k\nspacer-l\nours\ntail\n",
        "head\nspacer-a\nspacer-b\nspacer-c\nspacer-d\nspacer-e\nspacer-f\ntheirs-context\nspacer-g\nspacer-h\nspacer-i\nspacer-j\nspacer-k\nspacer-l\ntheirs\ntail\n",
    )
}

#[test]
fn conflict_editor_ranges_follow_auto_merged_insertion_before_conflict() {
    let fixture = auto_merged_insertion_fixture("auto-merged-insertion");
    let conflict = single_conflict(&fixture);
    let editor = conflict.editor.expect("regular conflict has editor content");
    let ours = conflict.ours.expect("ours stage");
    let theirs = conflict.theirs.expect("theirs stage");
    assert_eq!(editor.hunks.len(), EXPECTED_HUNK_COUNT);
    assert_eq!(conflict.hunks.len(), EXPECTED_HUNK_COUNT);
    assert_eq!((editor.hunks[0].start_line, editor.hunks[0].end_line), (15, 16));
    assert_eq!((conflict.hunks[0].ours_start, conflict.hunks[0].ours_end), (14, 15));
    assert_eq!((conflict.hunks[0].theirs_start, conflict.hunks[0].theirs_end), (14, 15));
    assert_eq!(
        ours.content.split_inclusive(|byte| *byte == b'\n').nth(14),
        Some(b"ours\n".as_slice())
    );
    assert_eq!(
        theirs.content.split_inclusive(|byte| *byte == b'\n').nth(14),
        Some(b"theirs\n".as_slice())
    );
}

#[test]
fn conflict_editor_classifies_side_unique_lines_outside_hunks() {
    use shared_types::ConflictOutsideLine::{Common, Ours, Theirs};

    let fixture = auto_merged_insertion_fixture("outside-provenance");
    let conflict = single_conflict(&fixture);
    let editor = conflict.editor.expect("regular conflict has editor content");
    assert_eq!(conflict.hunks.len(), EXPECTED_HUNK_COUNT);
    assert_eq!(editor.ours_provenance.len(), 16);
    assert_eq!(editor.theirs_provenance.len(), 16);
    assert_eq!(editor.ours_provenance[0], Common);
    assert_eq!(editor.ours_provenance[1], Ours);
    assert_eq!(editor.ours_provenance[7], Common);
    assert_eq!(editor.theirs_provenance[1], Common);
    assert_eq!(editor.theirs_provenance[7], Theirs);
    assert_eq!(editor.theirs_provenance[15], Common);
}

#[test]
fn conflict_hunk_ranges_track_repeated_and_empty_fragments() {
    let fixture = build_fixture("structural-ranges");
    write_file(
        &fixture.path,
        CONFLICT_FILE,
        "repeat\n<<<<<<< ours\n=======\nincoming\n>>>>>>> theirs\nmiddle\n<<<<<<< ours\nrepeat\n=======\nchanged\n>>>>>>> theirs\nend\n",
    );
    let conflict = single_conflict(&fixture);
    assert_eq!(conflict.hunks.len(), 2);
    assert_eq!((conflict.hunks[0].ours_start, conflict.hunks[0].ours_end), (1, 1));
    assert_eq!((conflict.hunks[0].theirs_start, conflict.hunks[0].theirs_end), (1, 2));
    assert_eq!((conflict.hunks[1].ours_start, conflict.hunks[1].ours_end), (2, 3));
    assert_eq!((conflict.hunks[1].theirs_start, conflict.hunks[1].theirs_end), (3, 4));
}

#[test]
fn get_merge_conflicts_rejects_oversized_worktree_file() {
    let fixture = build_fixture("oversized-worktree");
    let file = std::fs::OpenOptions::new()
        .write(true)
        .open(fixture.path.join(&fixture.conflict_path))
        .expect("open conflict worktree file");
    file.set_len(OVERSIZED_CONFLICT_BYTES).expect("extend conflict worktree file");

    let result = git_engine::get_merge_conflicts(repo_path(&fixture));

    assert!(matches!(result, Err(shared_errors::Error::Conflict { .. })));
}

#[test]
fn get_merge_conflicts_rejects_parent_symlink_outside_repository() {
    let mut fixture = build_fixture_with_conflict_path("parent-symlink", NESTED_CONFLICT_FILE);
    let outside_path = create_outside_path(&mut fixture, "parent-symlink");
    write_file(&outside_path, CONFLICT_FILE, &conflict_marker_content());
    std::fs::remove_dir_all(fixture.path.join("nested"))
        .expect("fixture conflict parent directory must be removable");
    symlink(&outside_path, fixture.path.join("nested"))
        .expect("fixture conflict parent symlink must be creatable");

    assert_validation_rejection(&fixture);
}

#[test]
fn get_merge_conflicts_lists_replaced_symlink_without_following_it() {
    let mut fixture = build_fixture("file-symlink");
    let outside_path = create_outside_path(&mut fixture, "file-symlink");
    let outside_file = outside_path.join(CONFLICT_FILE);
    std::fs::write(&outside_file, conflict_marker_content())
        .expect("outside conflict file must be writable");
    std::fs::remove_file(fixture.path.join(&fixture.conflict_path))
        .expect("fixture conflict file must be removable");
    symlink(&outside_file, fixture.path.join(&fixture.conflict_path))
        .expect("fixture conflict symlink must be creatable");

    let conflict = single_conflict(&fixture);
    assert!(conflict.hunks.is_empty(), "symlink has no text conflict hunks");
    assert_eq!(
        std::fs::read(&outside_file).expect("outside file must remain readable"),
        conflict_marker_content().as_bytes()
    );
}

#[test]
fn get_merge_conflicts_reads_regular_conflict_path_inside_repository() {
    let fixture = build_fixture("regular-file");
    let conflicts =
        git_engine::get_merge_conflicts(repo_path(&fixture)).expect("conflicts must enumerate");
    let population =
        conflicts.iter().filter(|conflict| conflict.path == fixture.conflict_path).count();
    assert!(population >= 1, "expected at least one in-repository conflict, got {population}");
    assert_eq!(population, EXPECTED_CONFLICT_COUNT, "unexpected in-repository conflict count");
    let conflict = conflicts.into_iter().next().expect("fixture conflict must be present");
    let hunk_population = conflict.hunks.len();

    assert!(
        hunk_population >= 1,
        "expected at least one regular conflict hunk, got {hunk_population}"
    );
    assert_eq!(hunk_population, EXPECTED_HUNK_COUNT, "regular conflict must be read");
}

#[test]
pub(super) fn resolve_merge_conflicts_accepts_ours() {
    let fixture = build_fixture("ours");
    let conflict = single_conflict(&fixture);
    let resolutions =
        vec![ConflictResolution { path: conflict.path, choice: ConflictResolutionChoice::Ours }];

    git_engine::resolve_merge_conflicts(repo_path(&fixture), &resolutions)
        .expect("ours resolution must succeed");

    assert_resolved(&fixture, OURS_CONTENT.as_bytes());
}

#[test]
fn resolve_merge_conflicts_accepts_theirs() {
    let fixture = build_fixture("theirs");
    let conflict = single_conflict(&fixture);
    let resolutions =
        vec![ConflictResolution { path: conflict.path, choice: ConflictResolutionChoice::Theirs }];

    git_engine::resolve_merge_conflicts(repo_path(&fixture), &resolutions)
        .expect("theirs resolution must succeed");

    assert_resolved(&fixture, THEIRS_CONTENT.as_bytes());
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
    let resolutions = vec![ConflictResolution { path: conflict.path, choice }];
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
    let resolutions =
        vec![ConflictResolution { path: conflict.path, choice: ConflictResolutionChoice::Ours }];

    git_engine::resolve_merge_conflicts(repo_path(&fixture), &resolutions)
        .expect("filtered resolution must succeed");

    assert_resolved(&fixture, FILTERED_CONTENT);
    let index = fixture.repo.index().expect("index must be readable");
    let entry = index.get_path(Path::new(CONFLICT_FILE), 0).expect("resolved path must be staged");
    let blob = fixture.repo.find_blob(entry.id).expect("resolved blob must exist");
    assert_eq!(blob.content(), OURS_CONTENT.as_bytes(), "index must retain canonical content");
}

#[test]
fn resolve_merge_conflicts_expands_ident_with_resolved_blob_oid() {
    let fixture = build_fixture("ident-filter");
    std::fs::write(fixture.path.join(".gitattributes"), IDENT_ATTRIBUTES)
        .expect("attributes must be writable");
    let conflict = single_conflict(&fixture);
    let resolutions = vec![ConflictResolution {
        path: conflict.path,
        choice: ConflictResolutionChoice::Merged { content: IDENT_CONTENT.to_vec() },
    }];

    git_engine::resolve_merge_conflicts(repo_path(&fixture), &resolutions)
        .expect("ident resolution must succeed");

    let mut index = fixture.repo.index().expect("index must be readable");
    index.read(true).expect("index must reload from disk");
    assert!(!index.has_conflicts(), "resolution must clear conflict stages");
    let entry = index.get_path(Path::new(CONFLICT_FILE), 0).expect("resolved path must be staged");
    let blob = fixture.repo.find_blob(entry.id).expect("resolved blob must exist");
    assert_eq!(blob.content(), IDENT_CONTENT, "index must retain canonical content");
    let expected = format!("$Id: {} $\n", entry.id);
    assert_eq!(
        std::fs::read(fixture.path.join(CONFLICT_FILE)).expect("resolved file must be readable"),
        expected.as_bytes()
    );
}

#[test]
fn resolve_merge_conflicts_accepts_supplied_merged_content() {
    let fixture = build_fixture("merged");
    let conflict = single_conflict(&fixture);
    let resolutions = vec![ConflictResolution {
        path: conflict.path,
        choice: ConflictResolutionChoice::Merged { content: MERGED_CONTENT.to_vec() },
    }];

    git_engine::resolve_merge_conflicts(repo_path(&fixture), &resolutions)
        .expect("merged resolution must succeed");

    assert_resolved(&fixture, MERGED_CONTENT);
}

#[test]
fn resolve_merge_conflicts_rejects_oversized_batches_and_merged_content() {
    let batch: Vec<ConflictResolution> = (0..=git_engine::MAX_CONFLICT_RESOLUTIONS)
        .map(|index| ConflictResolution {
            path: format!("file-{index}"),
            choice: ConflictResolutionChoice::Ours,
        })
        .collect();
    assert!(batch.len() >= 2, "expected multiple conflict resolutions");
    assert!(batch.len() > git_engine::MAX_CONFLICT_RESOLUTIONS);
    let batch_error = git_engine::resolve_merge_conflicts("", &batch)
        .expect_err("oversized conflict resolution batches must be rejected");
    assert!(matches!(batch_error, shared_errors::Error::Validation { .. }));

    let content = vec![0; git_engine::MAX_MERGED_CONFLICT_CONTENT_BYTES + 1];
    let resolutions = vec![ConflictResolution {
        path: CONFLICT_FILE.to_owned(),
        choice: ConflictResolutionChoice::Merged { content },
    }];
    let content_error = git_engine::resolve_merge_conflicts("", &resolutions)
        .expect_err("oversized merged conflict content must be rejected");
    assert!(matches!(content_error, shared_errors::Error::Validation { .. }));

    let resolutions: Vec<ConflictResolution> = (0..9)
        .map(|index| ConflictResolution {
            path: format!("file-{index}"),
            choice: ConflictResolutionChoice::Merged {
                content: vec![0; git_engine::MAX_MERGED_CONFLICT_CONTENT_BYTES],
            },
        })
        .collect();
    let batch_population = resolutions.len();
    assert!(batch_population >= 2, "expected multiple merged resolutions");
    let merged_bytes: usize = resolutions
        .iter()
        .map(|resolution| match &resolution.choice {
            ConflictResolutionChoice::Merged { content } => content.len(),
            ConflictResolutionChoice::Ours | ConflictResolutionChoice::Theirs => 0,
        })
        .sum();
    assert!(merged_bytes > git_engine::MAX_MERGED_CONFLICT_BATCH_BYTES);
    let batch_content_error = git_engine::resolve_merge_conflicts("", &resolutions)
        .expect_err("oversized merged conflict payloads must be rejected");
    assert!(matches!(batch_content_error, shared_errors::Error::Validation { .. }));
}

#[test]
fn missing_conflict_path_can_be_listed_and_restored() {
    let fixture = build_fixture("missing-path");
    std::fs::remove_file(fixture.path.join(CONFLICT_FILE))
        .expect("conflicted worktree path must be removable");

    let conflict = single_conflict(&fixture);
    assert!(conflict.hunks.is_empty(), "missing path has no worktree hunks");
    let resolutions =
        vec![ConflictResolution { path: conflict.path, choice: ConflictResolutionChoice::Ours }];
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
    let resolutions =
        vec![ConflictResolution { path: conflict.path, choice: ConflictResolutionChoice::Ours }];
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
    let resolutions =
        vec![ConflictResolution { path: conflict.path, choice: ConflictResolutionChoice::Ours }];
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
fn symlink_resolution_honours_disabled_core_symlinks() {
    let fixture = build_fixture("symlink-disabled");
    let mut index = fixture.repo.index().expect("index must be readable");
    let mut entry = index
        .get_path(Path::new(CONFLICT_FILE), OURS_STAGE)
        .expect("conflict must have an ours stage");
    entry.mode = SYMLINK_MODE;
    entry.id = fixture.repo.blob(SYMLINK_TARGET.as_bytes()).expect("link blob must be writable");
    index.add(&entry).expect("symlink stage must be writable");
    index.write().expect("conflicted index must be writable");
    fixture
        .repo
        .config()
        .expect("repository config must be readable")
        .set_bool("core.symlinks", false)
        .expect("core.symlinks must be configurable");

    let conflict = single_conflict(&fixture);
    let resolutions =
        vec![ConflictResolution { path: conflict.path, choice: ConflictResolutionChoice::Ours }];
    git_engine::resolve_merge_conflicts(repo_path(&fixture), &resolutions)
        .expect("symlink stage must resolve as a regular file");

    let resolved = fixture.path.join(CONFLICT_FILE);
    assert!(
        std::fs::symlink_metadata(&resolved)
            .expect("resolved file metadata must be readable")
            .file_type()
            .is_file(),
        "core.symlinks=false must create a regular file"
    );
    assert_eq!(
        std::fs::read(&resolved).expect("resolved file must be readable"),
        SYMLINK_TARGET.as_bytes()
    );
    let mut index = fixture.repo.index().expect("index must be readable");
    index.read(true).expect("index must reload from disk");
    assert!(!index.has_conflicts(), "resolution must clear index conflict stages");
    assert_eq!(
        index.get_path(Path::new(CONFLICT_FILE), 0).expect("resolved path must be staged").mode,
        SYMLINK_MODE
    );
}

#[test]
fn resolve_merge_conflicts_preserves_restrictive_umask() {
    if std::env::var_os(UMASK_TEST_CHILD).is_none() {
        let status = Command::new(std::env::current_exe().expect("test executable must be found"))
            .arg("--exact")
            .arg("conflicts::resolve_merge_conflicts_preserves_restrictive_umask")
            .arg("--nocapture")
            .env(UMASK_TEST_CHILD, "1")
            .status()
            .expect("isolated umask test must run");
        assert!(status.success(), "isolated umask test must pass");
        return;
    }

    umask(Mode::from_raw_mode(RESTRICTIVE_UMASK));
    for (name, mode, expected_permissions) in [
        ("umask-regular", None, REGULAR_RESTRICTED_PERMISSIONS),
        ("umask-executable", Some(EXECUTABLE_MODE), EXECUTABLE_RESTRICTED_PERMISSIONS),
    ] {
        let fixture = build_fixture(name);
        if let Some(mode) = mode {
            let mut index = fixture.repo.index().expect("index must be readable");
            let mut entry = index
                .get_path(Path::new(CONFLICT_FILE), OURS_STAGE)
                .expect("conflict must have an ours stage");
            entry.mode = mode;
            index.add(&entry).expect("executable stage must be writable");
            index.write().expect("conflicted index must be writable");
        }
        let conflict = single_conflict(&fixture);
        let resolutions = vec![ConflictResolution {
            path: conflict.path,
            choice: ConflictResolutionChoice::Ours,
        }];
        git_engine::resolve_merge_conflicts(repo_path(&fixture), &resolutions)
            .expect("conflict must resolve under a restrictive umask");
        assert_resolved(&fixture, OURS_CONTENT.as_bytes());
        let permissions = std::fs::metadata(fixture.path.join(CONFLICT_FILE))
            .expect("resolved file metadata must be readable")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(permissions, expected_permissions, "resolved file must respect umask");
    }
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
    let resolutions =
        vec![ConflictResolution { path: conflict.path, choice: ConflictResolutionChoice::Ours }];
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
    let resolutions =
        vec![ConflictResolution { path: conflict.path, choice: ConflictResolutionChoice::Ours }];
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
fn resolving_regular_stage_replaces_worktree_symlink_without_following_it() {
    let mut fixture = build_fixture("regular-stage-replaced-symlink");
    let conflict = single_conflict(&fixture);
    let outside = create_outside_path(&mut fixture, "regular-stage-replaced-symlink");
    let outside_file = outside.join(CONFLICT_FILE);
    std::fs::write(&outside_file, INITIAL_CONTENT).expect("outside file must be writable");
    std::fs::remove_file(fixture.path.join(CONFLICT_FILE))
        .expect("conflicted worktree path must be removable");
    symlink(&outside_file, fixture.path.join(CONFLICT_FILE))
        .expect("replacement symlink must be creatable");

    let resolutions =
        vec![ConflictResolution { path: conflict.path, choice: ConflictResolutionChoice::Theirs }];
    git_engine::resolve_merge_conflicts(repo_path(&fixture), &resolutions)
        .expect("regular stage must replace the worktree symlink");

    assert_resolved(&fixture, THEIRS_CONTENT.as_bytes());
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
    let conflict = single_conflict(&fixture);
    let outside = create_outside_path(&mut fixture, "deleted-stage-replaced-symlink");
    let outside_file = outside.join(CONFLICT_FILE);
    std::fs::write(&outside_file, INITIAL_CONTENT).expect("outside file must be writable");
    std::fs::remove_file(fixture.path.join(CONFLICT_FILE))
        .expect("conflicted worktree path must be removable");
    symlink(&outside_file, fixture.path.join(CONFLICT_FILE))
        .expect("replacement symlink must be creatable");

    let resolutions =
        vec![ConflictResolution { path: conflict.path, choice: ConflictResolutionChoice::Ours }];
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
        let resolutions = vec![ConflictResolution { path, choice: ConflictResolutionChoice::Ours }];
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

    let resolutions = vec![
        ConflictResolution {
            path: CONFLICT_FILE.to_string(),
            choice: ConflictResolutionChoice::Ours,
        },
        ConflictResolution {
            path: SECOND_CONFLICT_FILE.to_string(),
            choice: ConflictResolutionChoice::Ours,
        },
    ];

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
