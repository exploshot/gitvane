use crate::common;

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use common::{commit_all, scratch_repo_path, write_file};
use git2::{ObjectType, Oid, Repository, WorktreeAddOptions};
use shared_errors::Error;
use shared_types::{
    WorkingFileRead, WorkingFileSaveRequest, WorkingFileUnavailable, WorkingFileVersion,
};

const SENTINEL_PATH: &str = "sentinel.txt";
const SENTINEL_BYTES: &[u8] = b"sentinel\xff";
const TRACKED: &str = "a.txt";
const NEIGHBOUR: &str = "b.txt";
const INITIAL: &str = "line1\nline2\n";
const NEIGHBOUR_INITIAL: &str = "neighbour\n";
const EDITED: &str = "line1\nline2 changed\nline3\n";
const MAX_EDIT_BYTES: usize = 4 * 1024 * 1024;
const EXECUTABLE_MODE: u32 = 0o755;
const EXECUTABLE_FILE: &str = "executable.txt";
const EXECUTABLE_INITIAL: &str = "initial\n";
const EXECUTABLE_EDITED: &str = "edited\n";
const MINIMUM_REJECTED_PATHS: usize = 6;
const MINIMUM_UNAVAILABLE_SUBJECTS: usize = 4;
const MINIMUM_SCOPE_REPLAYS: usize = 4;
const OTHER_BLOB_OID: &str = "0000000000000000000000000000000000000001";
const LINKED_BRANCH: &str = "linked";
const BENCH_FILE: &str = "bench-payload";
const BENCH_BYTES: usize = 1024 * 1024;
const BENCH_MODE: u32 = 0o644;

#[test]
fn inspect_working_file_reads_untracked_bytes_mode_and_mtime() {
    let fixture = Fixture::new("inspect-benchmark-payload");
    let path = fixture.repo_dir.join(BENCH_FILE);
    std::fs::write(&path, vec![b'Z'; BENCH_BYTES]).expect("write payload");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(BENCH_MODE))
        .expect("set payload mode");
    let expected_modified =
        std::fs::metadata(&path).expect("payload metadata").modified().expect("payload mtime");
    let inspected =
        git_engine::inspect_working_file(fixture.repo_path(), BENCH_FILE).expect("inspect payload");
    assert_eq!(inspected.bytes.len(), BENCH_BYTES);
    assert!(inspected.bytes.iter().all(|byte| *byte == b'Z'));
    assert_eq!(inspected.mode, BENCH_MODE);
    assert_eq!(inspected.modified, expected_modified);
    assert!(git_engine::inspect_working_file(fixture.repo_path(), "../outside").is_err());
    std::os::unix::fs::symlink(&path, fixture.repo_dir.join("payload-link"))
        .expect("create payload symlink");
    assert!(git_engine::inspect_working_file(fixture.repo_path(), "payload-link").is_err());
}

struct Fixture {
    root: PathBuf,
    repo_dir: PathBuf,
    outside: PathBuf,
    repo: Repository,
    sentinel: String,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        assert_eq!(std::fs::read(self.repo_dir.join(SENTINEL_PATH)).unwrap(), SENTINEL_BYTES);
        assert_eq!(index_entry(&self.repo, SENTINEL_PATH), self.sentinel);
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

impl Fixture {
    fn new(name: &str) -> Self {
        let root = scratch_repo_path(name);
        let repo_dir = root.join("repo");
        let outside = root.join("outside");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&repo_dir).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        let repo = Repository::init(&repo_dir).unwrap();

        std::fs::write(repo_dir.join(SENTINEL_PATH), SENTINEL_BYTES).unwrap();
        write_file(&repo_dir, TRACKED, INITIAL);
        write_file(&repo_dir, NEIGHBOUR, NEIGHBOUR_INITIAL);
        stage(&repo, SENTINEL_PATH);
        stage(&repo, TRACKED);
        stage(&repo, NEIGHBOUR);
        commit_all(&repo, "initial commit", None);

        let sentinel = index_entry(&repo, SENTINEL_PATH);
        Fixture { root, repo_dir, outside, repo, sentinel }
    }

    fn repo_path(&self) -> &str {
        self.repo_dir.to_str().unwrap()
    }

    fn bytes(&self, relative: &str) -> Vec<u8> {
        std::fs::read(self.repo_dir.join(relative)).unwrap()
    }
}

fn stage(repo: &Repository, relative: &str) {
    let mut index = repo.index().unwrap();
    index.add_path(Path::new(relative)).unwrap();
    index.write().unwrap();
}

fn index_entry(repo: &Repository, relative: &str) -> String {
    let mut index = repo.index().unwrap();
    index.read(false).unwrap();
    index.get_path(Path::new(relative), 0).unwrap().id.to_string()
}

fn read_editable(repo_path: &str, path: &str) -> (String, WorkingFileVersion) {
    match git_engine::read_working_file(repo_path, path).unwrap() {
        WorkingFileRead::Editable { content, version, .. } => (content, version),
        other => panic!("expected an editable file, got {other:?}"),
    }
}

fn unavailable_reason(repo_path: &str, path: &str) -> WorkingFileUnavailable {
    match git_engine::read_working_file(repo_path, path).unwrap() {
        WorkingFileRead::Unavailable { reason, .. } => reason,
        other => panic!("expected an unavailable file, got {other:?}"),
    }
}

fn seeded_version(fixture: &Fixture, relative: &str) -> WorkingFileVersion {
    write_file(&fixture.repo_dir, relative, INITIAL);
    let (_, version) = read_editable(fixture.repo_path(), relative);
    version
}

fn blob_of(text: &str) -> String {
    Oid::hash_object(ObjectType::Blob, text.as_bytes()).unwrap().to_string()
}

fn save(
    repo_path: &str,
    path: &str,
    content: &str,
    version: WorkingFileVersion,
) -> Result<shared_types::WorkingFileSave, Error> {
    let request =
        WorkingFileSaveRequest { path: path.to_string(), content: content.to_string(), version };
    git_engine::save_working_file(repo_path, &request)
}

fn is_refusal(error: &Error) -> bool {
    matches!(
        error,
        Error::Validation { .. }
            | Error::WorkingFileStale { .. }
            | Error::WorkingFileUnsupported { .. }
            | Error::WorkingFile { .. }
    )
}

#[test]
fn saving_a_selected_file_writes_exact_bytes_and_leaves_index_and_neighbours_alone() {
    let fixture = Fixture::new("working-file-save");
    let staged_before = index_entry(&fixture.repo, TRACKED);
    let (content, version) = read_editable(fixture.repo_path(), TRACKED);
    assert_eq!(content, INITIAL, "the read returns the working-tree bytes verbatim");
    assert_eq!(version.mode & 0o111, 0, "an ordinary file carries no execute bits");

    let saved = save(fixture.repo_path(), TRACKED, EDITED, version.clone()).unwrap();

    assert_eq!(fixture.bytes(TRACKED), EDITED.as_bytes());
    assert_eq!(fixture.bytes(NEIGHBOUR), NEIGHBOUR_INITIAL.as_bytes());
    assert_ne!(saved.version.blob_oid, version.blob_oid, "the saved version advanced");
    assert_eq!(saved.version.mode, version.mode, "the file mode is preserved");
    assert_eq!(index_entry(&fixture.repo, TRACKED), staged_before, "the index is not staged");
    let (reread, reread_version) = read_editable(fixture.repo_path(), TRACKED);
    assert_eq!(reread, EDITED);
    assert_eq!(reread_version, saved.version);
}

#[test]
fn saving_empty_text_truncates_the_file_to_zero_bytes() {
    let fixture = Fixture::new("working-file-empty");
    let (_, version) = read_editable(fixture.repo_path(), TRACKED);

    save(fixture.repo_path(), TRACKED, "", version).unwrap();

    assert_eq!(fixture.bytes(TRACKED), Vec::<u8>::new());
    let (content, _) = read_editable(fixture.repo_path(), TRACKED);
    assert_eq!(content, "");
}

#[test]
fn saving_preserves_crlf_endings_and_a_missing_final_newline() {
    let fixture = Fixture::new("working-file-crlf");
    let (_, version) = read_editable(fixture.repo_path(), TRACKED);
    let requested = "alpha\r\nbeta\r\ngamma";

    save(fixture.repo_path(), TRACKED, requested, version).unwrap();

    assert_eq!(fixture.bytes(TRACKED), requested.as_bytes(), "no newline normalisation happens");
    let (roundtrip, _) = read_editable(fixture.repo_path(), TRACKED);
    assert_eq!(roundtrip, requested);
}

#[test]
fn an_external_edit_makes_the_save_stale_and_the_newer_bytes_survive() {
    let fixture = Fixture::new("working-file-stale");
    let (_, version) = read_editable(fixture.repo_path(), TRACKED);
    let external = "written by another process\n";
    write_file(&fixture.repo_dir, TRACKED, external);

    let error = save(fixture.repo_path(), TRACKED, EDITED, version.clone()).unwrap_err();

    assert!(matches!(error, Error::WorkingFileStale { .. }), "unexpected error: {error}");
    assert_eq!(fixture.bytes(TRACKED), external.as_bytes(), "the newer bytes are not overwritten");

    let mismatched = WorkingFileVersion { blob_oid: OTHER_BLOB_OID.to_string(), ..version };
    let error = save(fixture.repo_path(), TRACKED, EDITED, mismatched).unwrap_err();
    assert!(matches!(error, Error::WorkingFileStale { .. }), "unexpected error: {error}");
    assert_eq!(fixture.bytes(TRACKED), external.as_bytes());
}

#[test]
fn a_version_token_is_bound_to_its_worktree_and_relative_path() {
    let fixture = Fixture::new("working-file-scope");
    write_file(&fixture.repo_dir, "twin.txt", INITIAL);
    let (_, tracked) = read_editable(fixture.repo_path(), TRACKED);
    let (_, twin) = read_editable(fixture.repo_path(), "twin.txt");
    assert_eq!(tracked.blob_oid, twin.blob_oid, "the two paths hold identical bytes");
    assert_ne!(tracked.scope, twin.scope, "the scope separates two paths in one worktree");

    let other_dir = fixture.root.join("other");
    std::fs::create_dir_all(&other_dir).unwrap();
    Repository::init(&other_dir).unwrap();
    write_file(&other_dir, TRACKED, INITIAL);
    let other = other_dir.to_str().unwrap();
    let (_, elsewhere) = read_editable(other, TRACKED);
    assert_eq!(elsewhere.blob_oid, tracked.blob_oid, "the two repositories hold identical bytes");
    assert_ne!(elsewhere.scope, tracked.scope, "the scope separates two repositories");

    let replays = [
        (other, TRACKED, tracked.clone()),
        (fixture.repo_path(), TRACKED, elsewhere.clone()),
        (fixture.repo_path(), "twin.txt", tracked.clone()),
        (fixture.repo_path(), TRACKED, twin.clone()),
    ];
    let expected = replays.len();
    let mut rejected = 0usize;
    for (repo, path, token) in replays {
        rejected += 1;
        let error = save(repo, path, EDITED, token)
            .err()
            .unwrap_or_else(|| panic!("save accepted a foreign token for '{path}'"));
        assert!(matches!(error, Error::WorkingFileUnsupported { .. }), "unexpected error: {error}");
    }

    assert_eq!(rejected, expected, "every replay case ran");
    assert!(rejected >= MINIMUM_SCOPE_REPLAYS, "only {rejected} replay cases ran");
    assert_eq!(fixture.bytes(TRACKED), INITIAL.as_bytes());
    assert_eq!(fixture.bytes("twin.txt"), INITIAL.as_bytes());
    assert_eq!(std::fs::read(other_dir.join(TRACKED)).unwrap(), INITIAL.as_bytes());
}

#[test]
fn replacing_the_file_inode_with_identical_bytes_makes_the_token_stale() {
    let fixture = Fixture::new("working-file-inode");
    let staged_before = index_entry(&fixture.repo, TRACKED);
    let (_, version) = read_editable(fixture.repo_path(), TRACKED);
    let replacement = fixture.repo_dir.join("replacement.tmp");
    std::fs::write(&replacement, INITIAL).unwrap();
    std::fs::rename(&replacement, fixture.repo_dir.join(TRACKED)).unwrap();

    let (content, replaced) = read_editable(fixture.repo_path(), TRACKED);
    assert_eq!(content, INITIAL, "the replacement carries identical bytes");
    assert_eq!(replaced.blob_oid, version.blob_oid, "a content hash cannot see the replacement");
    assert_ne!(replaced.identity, version.identity, "the identity follows the inode");

    let error = save(fixture.repo_path(), TRACKED, EDITED, version).unwrap_err();

    assert!(matches!(error, Error::WorkingFileStale { .. }), "unexpected error: {error}");
    assert_eq!(fixture.bytes(TRACKED), INITIAL.as_bytes());
    assert_eq!(index_entry(&fixture.repo, TRACKED), staged_before, "the index is untouched");
}

#[test]
fn the_saved_version_describes_the_submitted_bytes_not_later_disk_content() {
    let fixture = Fixture::new("working-file-published-version");
    let (_, version) = read_editable(fixture.repo_path(), TRACKED);
    let expected = blob_of(EDITED);

    let saved = save(fixture.repo_path(), TRACKED, EDITED, version.clone()).unwrap();

    assert_eq!(saved.version.blob_oid, expected, "the result hashes the submitted text");
    assert_eq!(saved.version.scope, version.scope, "the scope survives the save");
    assert_ne!(saved.version.identity, version.identity, "publication produced a new identity");

    let later = "someone else entirely\n";
    write_file(&fixture.repo_dir, TRACKED, later);
    let (content, after) = read_editable(fixture.repo_path(), TRACKED);

    assert_eq!(content, later);
    assert_ne!(after.blob_oid, saved.version.blob_oid, "the later write is a different version");
    assert_eq!(saved.version.blob_oid, expected, "the save never adopted the later content");
}

#[test]
fn a_deleted_file_cannot_be_recreated_through_a_save() {
    let fixture = Fixture::new("working-file-deleted");
    let (_, version) = read_editable(fixture.repo_path(), TRACKED);
    std::fs::remove_file(fixture.repo_dir.join(TRACKED)).unwrap();

    let error = save(fixture.repo_path(), TRACKED, EDITED, version).unwrap_err();

    assert!(matches!(error, Error::WorkingFileUnsupported { .. }), "unexpected error: {error}");
    assert!(!fixture.repo_dir.join(TRACKED).exists(), "the save did not recreate the file");
    assert_eq!(unavailable_reason(fixture.repo_path(), TRACKED), WorkingFileUnavailable::Missing);
}

#[test]
fn traversal_absolute_and_git_metadata_paths_are_refused_on_both_operations() {
    let fixture = Fixture::new("working-file-paths");
    let escape = fixture.outside.join("escape.txt");
    std::fs::write(&escape, b"outside\n").unwrap();
    let config_before = std::fs::read(fixture.repo_dir.join(".git/config")).unwrap();
    let (_, version) = read_editable(fixture.repo_path(), TRACKED);
    let candidates = [
        "../outside/escape.txt",
        "./../outside/escape.txt",
        "/etc/passwd",
        ".git/config",
        ".GIT/config",
        "a.txt\u{0}b",
        "",
    ];

    let mut checked = 0usize;
    for candidate in candidates {
        checked += 1;
        let read = git_engine::read_working_file(fixture.repo_path(), candidate);
        let error = read.err().unwrap_or_else(|| panic!("read accepted '{candidate}'"));
        assert!(is_refusal(&error), "read of '{candidate}' gave {error}");
        let error = save(fixture.repo_path(), candidate, EDITED, version.clone())
            .err()
            .unwrap_or_else(|| panic!("save accepted '{candidate}'"));
        assert!(is_refusal(&error), "save of '{candidate}' gave {error}");
    }

    assert!(checked >= MINIMUM_REJECTED_PATHS, "only {checked} rejection cases ran");
    assert_eq!(std::fs::read(&escape).unwrap(), b"outside\n");
    assert_eq!(std::fs::read(fixture.repo_dir.join(".git/config")).unwrap(), config_before);
    assert_eq!(fixture.bytes(TRACKED), INITIAL.as_bytes());
}

#[test]
fn a_symlinked_entry_is_unavailable_and_its_target_is_never_written() {
    let fixture = Fixture::new("working-file-symlink");
    let target = fixture.outside.join("target.txt");
    std::fs::write(&target, b"target\n").unwrap();
    std::os::unix::fs::symlink(&target, fixture.repo_dir.join("link.txt")).unwrap();
    let (_, version) = read_editable(fixture.repo_path(), TRACKED);

    assert_eq!(
        unavailable_reason(fixture.repo_path(), "link.txt"),
        WorkingFileUnavailable::NotRegularFile
    );
    let error = save(fixture.repo_path(), "link.txt", EDITED, version).unwrap_err();

    assert!(matches!(error, Error::WorkingFileUnsupported { .. }), "unexpected error: {error}");
    assert_eq!(std::fs::read(&target).unwrap(), b"target\n");
}

#[test]
fn replacing_an_ancestor_directory_with_a_symlink_refuses_the_save() {
    let fixture = Fixture::new("working-file-ancestor");
    std::fs::create_dir_all(fixture.repo_dir.join("dir")).unwrap();
    write_file(&fixture.repo_dir, "dir/file.txt", INITIAL);
    let (_, version) = read_editable(fixture.repo_path(), "dir/file.txt");

    let decoy = fixture.outside.join("dir");
    std::fs::create_dir_all(&decoy).unwrap();
    std::fs::write(decoy.join("file.txt"), b"decoy\n").unwrap();
    std::fs::remove_dir_all(fixture.repo_dir.join("dir")).unwrap();
    std::os::unix::fs::symlink(&decoy, fixture.repo_dir.join("dir")).unwrap();

    let error = save(fixture.repo_path(), "dir/file.txt", EDITED, version).unwrap_err();

    assert!(matches!(error, Error::WorkingFileUnsupported { .. }), "unexpected error: {error}");
    assert_eq!(std::fs::read(decoy.join("file.txt")).unwrap(), b"decoy\n");
}

#[test]
fn moving_the_ancestor_directory_between_read_and_save_refuses_the_write() {
    let fixture = Fixture::new("working-file-ancestor-move");
    std::fs::create_dir_all(fixture.repo_dir.join("dir")).unwrap();
    write_file(&fixture.repo_dir, "dir/file.txt", INITIAL);
    let (_, version) = read_editable(fixture.repo_path(), "dir/file.txt");

    std::fs::rename(fixture.repo_dir.join("dir"), fixture.repo_dir.join("moved")).unwrap();
    std::fs::create_dir_all(fixture.repo_dir.join("dir")).unwrap();
    write_file(&fixture.repo_dir, "dir/file.txt", INITIAL);

    let error = save(fixture.repo_path(), "dir/file.txt", EDITED, version).unwrap_err();

    assert!(matches!(error, Error::WorkingFileStale { .. }), "unexpected error: {error}");
    assert_eq!(std::fs::read(fixture.repo_dir.join("moved/file.txt")).unwrap(), INITIAL.as_bytes());
    assert_eq!(std::fs::read(fixture.repo_dir.join("dir/file.txt")).unwrap(), INITIAL.as_bytes());
}

#[test]
fn a_nested_repository_boundary_is_refused() {
    let fixture = Fixture::new("working-file-nested");
    std::fs::create_dir_all(fixture.repo_dir.join("sub")).unwrap();
    let version = seeded_version(&fixture, "sub/inner.txt");
    let nested = fixture.repo_dir.join("sub");
    Repository::init(&nested).unwrap();

    let error = git_engine::read_working_file(fixture.repo_path(), "sub/inner.txt").unwrap_err();
    assert!(matches!(error, Error::WorkingFileUnsupported { .. }), "unexpected error: {error}");

    let error = save(fixture.repo_path(), "sub/inner.txt", EDITED, version).unwrap_err();
    assert!(matches!(error, Error::WorkingFileUnsupported { .. }), "unexpected error: {error}");
    assert_eq!(std::fs::read(nested.join("inner.txt")).unwrap(), INITIAL.as_bytes());
}

#[test]
fn missing_binary_oversized_and_non_utf8_inputs_report_typed_unavailability() {
    let fixture = Fixture::new("working-file-unavailable");
    std::fs::create_dir_all(fixture.repo_dir.join("plain")).unwrap();
    let mut subjects: Vec<(&str, WorkingFileUnavailable, WorkingFileVersion)> = Vec::new();

    let absent = seeded_version(&fixture, "absent.txt");
    std::fs::remove_file(fixture.repo_dir.join("absent.txt")).unwrap();
    subjects.push(("absent.txt", WorkingFileUnavailable::Missing, absent));

    let binary = seeded_version(&fixture, "binary.bin");
    std::fs::write(fixture.repo_dir.join("binary.bin"), b"head\x00tail").unwrap();
    subjects.push(("binary.bin", WorkingFileUnavailable::Binary, binary));

    let latin = seeded_version(&fixture, "latin.txt");
    std::fs::write(fixture.repo_dir.join("latin.txt"), b"caf\xe9\n").unwrap();
    subjects.push(("latin.txt", WorkingFileUnavailable::NotUtf8, latin));

    let huge = seeded_version(&fixture, "huge.txt");
    std::fs::write(fixture.repo_dir.join("huge.txt"), vec![b'a'; MAX_EDIT_BYTES + 1]).unwrap();
    subjects.push(("huge.txt", WorkingFileUnavailable::TooLarge, huge));

    let folder = seeded_version(&fixture, "folder");
    std::fs::remove_file(fixture.repo_dir.join("folder")).unwrap();
    std::fs::create_dir(fixture.repo_dir.join("folder")).unwrap();
    subjects.push(("folder", WorkingFileUnavailable::NotRegularFile, folder));

    let inner = seeded_version(&fixture, "plain/keep.txt");
    std::fs::remove_file(fixture.repo_dir.join("plain/keep.txt")).unwrap();
    subjects.push(("plain/keep.txt", WorkingFileUnavailable::Missing, inner));

    let mut checked = 0usize;
    for (relative, expected, version) in &subjects {
        checked += 1;
        assert_eq!(unavailable_reason(fixture.repo_path(), relative), *expected, "{relative}");
        let error = save(fixture.repo_path(), relative, EDITED, version.clone()).unwrap_err();
        assert!(matches!(error, Error::WorkingFileUnsupported { .. }), "{relative}: {error}");
    }

    assert!(checked >= MINIMUM_UNAVAILABLE_SUBJECTS, "only {checked} unavailable subjects ran");
    assert_eq!(std::fs::read(fixture.repo_dir.join("binary.bin")).unwrap(), b"head\x00tail");
    assert_eq!(std::fs::read(fixture.repo_dir.join("latin.txt")).unwrap(), b"caf\xe9\n");
    assert_eq!(std::fs::read(fixture.repo_dir.join("huge.txt")).unwrap().len(), MAX_EDIT_BYTES + 1);
}

#[test]
fn an_oversized_or_nul_bearing_draft_is_refused_before_any_write() {
    let fixture = Fixture::new("working-file-draft-limits");
    let (_, version) = read_editable(fixture.repo_path(), TRACKED);
    let oversized = "a".repeat(MAX_EDIT_BYTES + 1);

    let error = save(fixture.repo_path(), TRACKED, &oversized, version.clone()).unwrap_err();
    assert!(matches!(error, Error::WorkingFileUnsupported { .. }), "unexpected error: {error}");

    let error = save(fixture.repo_path(), TRACKED, "text\u{0}text", version.clone()).unwrap_err();
    assert!(matches!(error, Error::WorkingFileUnsupported { .. }), "unexpected error: {error}");

    let malformed = WorkingFileVersion { blob_oid: "NOTHEX".to_string(), ..version.clone() };
    let error = save(fixture.repo_path(), TRACKED, EDITED, malformed).unwrap_err();
    assert!(matches!(error, Error::WorkingFileUnsupported { .. }), "unexpected error: {error}");

    let forged = WorkingFileVersion { identity: "zz".repeat(20), ..version.clone() };
    let error = save(fixture.repo_path(), TRACKED, EDITED, forged).unwrap_err();
    assert!(matches!(error, Error::WorkingFileUnsupported { .. }), "unexpected error: {error}");

    let unscoped = WorkingFileVersion { scope: OTHER_BLOB_OID.to_string(), ..version };
    let error = save(fixture.repo_path(), TRACKED, EDITED, unscoped).unwrap_err();
    assert!(matches!(error, Error::WorkingFileUnsupported { .. }), "unexpected error: {error}");

    assert_eq!(fixture.bytes(TRACKED), INITIAL.as_bytes());
}

#[test]
fn an_executable_file_keeps_its_mode_across_a_save() {
    let fixture = Fixture::new("working-file-mode");
    let file = fixture.repo_dir.join(EXECUTABLE_FILE);
    std::fs::write(&file, EXECUTABLE_INITIAL).unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(EXECUTABLE_MODE)).unwrap();
    let (_, version) = read_editable(fixture.repo_path(), EXECUTABLE_FILE);
    assert_eq!(version.mode, EXECUTABLE_MODE);

    let saved = save(fixture.repo_path(), EXECUTABLE_FILE, EXECUTABLE_EDITED, version).unwrap();

    assert_eq!(saved.version.mode, EXECUTABLE_MODE);
    let mode = std::fs::metadata(&file).unwrap().permissions().mode() & 0o7777;
    assert_eq!(mode, EXECUTABLE_MODE, "the replacement kept the executable bit");
    assert_eq!(std::fs::read(&file).unwrap(), EXECUTABLE_EDITED.as_bytes());
}

#[test]
fn a_linked_worktree_save_touches_only_that_worktree() {
    let fixture = Fixture::new("working-file-linked");
    let head = fixture.repo.head().unwrap().peel_to_commit().unwrap();
    let branch = fixture.repo.branch(LINKED_BRANCH, &head, false).unwrap();
    let linked_path = fixture.root.join("linked");
    let mut options = WorktreeAddOptions::new();
    options.reference(Some(branch.get()));
    fixture.repo.worktree(LINKED_BRANCH, &linked_path, Some(&options)).unwrap();
    let worktrees = git_engine::list_worktrees(fixture.repo_path()).unwrap();
    assert_eq!(worktrees.len(), 2, "main and linked worktree population");

    let linked = linked_path.to_str().unwrap();
    let (content, version) = read_editable(linked, TRACKED);
    let (primary_content, primary) = read_editable(fixture.repo_path(), TRACKED);
    assert_eq!(content, INITIAL);
    assert_eq!(primary_content, INITIAL, "both trees hold identical bytes");
    assert_ne!(version.scope, primary.scope, "the scope separates the two worktrees");

    let error = save(fixture.repo_path(), TRACKED, EDITED, version.clone()).unwrap_err();
    assert!(matches!(error, Error::WorkingFileUnsupported { .. }), "unexpected error: {error}");
    assert_eq!(fixture.bytes(TRACKED), INITIAL.as_bytes(), "the linked token wrote nothing");

    save(linked, TRACKED, EDITED, version).unwrap();

    assert_eq!(std::fs::read(linked_path.join(TRACKED)).unwrap(), EDITED.as_bytes());
    assert_eq!(fixture.bytes(TRACKED), INITIAL.as_bytes(), "the primary checkout is untouched");

    std::fs::write(linked_path.join("linked-only.txt"), b"only here\n").unwrap();
    assert_eq!(
        unavailable_reason(fixture.repo_path(), "linked-only.txt"),
        WorkingFileUnavailable::Missing,
        "a linked-worktree path does not resolve against the primary checkout"
    );
}
