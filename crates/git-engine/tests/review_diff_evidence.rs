use crate::common;

use std::cell::Cell;
use std::path::Path;

use common::{commit_all, scratch_repo_path};
use git2::{ObjectType, Oid, Repository};
use shared_errors::Error;
use shared_types::{DiffFileStatus, DiffTarget};

use git_engine::{
    MAX_REVIEW_DIFF_PATCH_BYTES, ReviewDiffLineOrigin, ReviewDiffPatchEvidence,
    checked_review_file_diff, exact_tree_to_tree_review_evidence,
};

const COPY_SOURCE_PATH: &str = "copy-source.txt";
const COPIED_PATH: &str = "copied.txt";
const NON_UTF8_PATH: &str = "non-utf8.txt";
const NO_NEWLINE_PATH: &str = "no-newline.txt";
const RENAMED_PATH: &str = "renamed.txt";
const SOURCE_PATH: &str = "source.txt";
const RENAMED_BASE_CONTENT: &[u8] = b"shared one\nshared two\nshared three\nbefore\n";
const RENAMED_HEAD_CONTENT: &[u8] = b"shared one\nshared two\nshared three\nafter without newline";

struct Fixture {
    directory: std::path::PathBuf,
    repository: Repository,
    base: Oid,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.directory).unwrap();
    }
}

impl Fixture {
    fn new(name: &str) -> Self {
        let directory = scratch_repo_path(name);
        std::fs::create_dir_all(&directory).unwrap();
        let repository = Repository::init(&directory).unwrap();
        let base = commit_all(&repository, "base", None);
        Self { directory, repository, base }
    }

    fn path(&self) -> &str {
        self.directory.to_str().unwrap()
    }

    fn write_and_stage(&self, path: &str, bytes: &[u8]) {
        std::fs::write(self.directory.join(path), bytes).unwrap();
        let mut index = self.repository.index().unwrap();
        index.add_path(Path::new(path)).unwrap();
        index.write().unwrap();
    }

    fn remove_from_index(&self, path: &str) {
        let mut index = self.repository.index().unwrap();
        index.remove_path(Path::new(path)).unwrap();
        index.write().unwrap();
    }

    fn commit(&self, message: &str, parent: Oid) -> Oid {
        commit_all(&self.repository, message, Some(parent))
    }
}

fn patch_lines(
    file: &git_engine::ReviewDiffFileEvidence,
) -> Vec<&git_engine::ReviewDiffLineEvidence> {
    match &file.patch {
        ReviewDiffPatchEvidence::Available { hunks } => {
            hunks.iter().flat_map(|hunk| hunk.lines.iter()).collect()
        }
        ReviewDiffPatchEvidence::Unavailable { .. } => Vec::new(),
    }
}

#[test]
fn evidence_uses_one_similarity_policy_for_rename_copy_and_complete_inventory() {
    let fixture = Fixture::new("review-diff-rename-copy");
    fixture.write_and_stage(SOURCE_PATH, b"one\ntwo\nthree\n");
    fixture.write_and_stage(COPY_SOURCE_PATH, b"copy\nbody\n");
    let base = fixture.commit("source", fixture.base);
    std::fs::rename(fixture.directory.join(SOURCE_PATH), fixture.directory.join(RENAMED_PATH))
        .unwrap();
    fixture.remove_from_index(SOURCE_PATH);
    fixture.write_and_stage(RENAMED_PATH, b"one\ntwo\nthree\n");
    fixture.write_and_stage(COPIED_PATH, b"copy\nbody\n");
    let head = fixture.commit("rename and copy", base);

    let evidence =
        exact_tree_to_tree_review_evidence(fixture.path(), &base.to_string(), &head.to_string())
            .unwrap();

    assert_eq!(evidence.len(), 2);
    assert!(evidence.iter().any(|file| {
        file.status == DiffFileStatus::Renamed
            && file.old_path.as_deref() == Some(SOURCE_PATH.as_bytes())
            && file.new_path.as_deref() == Some(RENAMED_PATH.as_bytes())
    }));
    assert!(evidence.iter().any(|file| {
        file.status == DiffFileStatus::Added
            && file.old_path.is_none()
            && file.new_path.as_deref() == Some(COPIED_PATH.as_bytes())
    }));
}

#[test]
fn evidence_preserves_raw_non_utf8_lines_and_no_newline_marker_callbacks() {
    let fixture = Fixture::new("review-diff-lossless-lines");
    fixture.write_and_stage(NO_NEWLINE_PATH, b"before\nwithout newline");
    fixture.write_and_stage(NON_UTF8_PATH, &[b'a', b'\n', 0xff, b'\n']);
    let base = fixture.commit("base content", fixture.base);
    fixture.write_and_stage(NO_NEWLINE_PATH, b"before\nchanged without newline");
    fixture.write_and_stage(NON_UTF8_PATH, &[b'a', b'\n', 0xfe, b'\n']);
    let head = fixture.commit("lossless changes", base);

    let evidence =
        exact_tree_to_tree_review_evidence(fixture.path(), &base.to_string(), &head.to_string())
            .unwrap();
    assert_eq!(evidence.len(), 2);
    let no_newline = evidence
        .iter()
        .find(|file| file.new_path.as_deref() == Some(NO_NEWLINE_PATH.as_bytes()))
        .unwrap();
    let ReviewDiffPatchEvidence::Available { hunks } = &no_newline.patch else {
        panic!("text diff body must be available");
    };
    assert_eq!(hunks.len(), 1);
    assert!(hunks[0].raw_header.starts_with(b"@@"));
    let no_newline_lines = patch_lines(no_newline);
    assert!(no_newline_lines.iter().any(|line| {
        matches!(
            line.origin,
            ReviewDiffLineOrigin::ContextNoNewline
                | ReviewDiffLineOrigin::AdditionNoNewline
                | ReviewDiffLineOrigin::DeletionNoNewline
        )
    }));
    let projection = no_newline.compatible_review_diff_file().unwrap();
    assert!(!projection.eof_markers.is_empty());
    assert_eq!(projection.eof_markers[0].hunk_index, 0);
    assert!(matches!(
        projection.eof_markers[0].line.origin,
        ReviewDiffLineOrigin::ContextNoNewline
            | ReviewDiffLineOrigin::AdditionNoNewline
            | ReviewDiffLineOrigin::DeletionNoNewline
    ));
    let non_utf8 = evidence
        .iter()
        .find(|file| file.new_path.as_deref() == Some(NON_UTF8_PATH.as_bytes()))
        .unwrap();
    assert!(patch_lines(non_utf8).iter().any(|line| line.raw_content.contains(&0xfe)));
    assert!(non_utf8.compatible_review_diff_file().is_err());
}

#[test]
fn checked_projection_uses_the_effective_base_pair_and_preserves_rename_paths() {
    let fixture = Fixture::new("review-diff-projection-rename");
    fixture.write_and_stage(SOURCE_PATH, RENAMED_BASE_CONTENT);
    let effective_base = fixture.commit("effective base", fixture.base);
    fixture.write_and_stage("target.txt", b"target tip\n");
    let target_tip = fixture.commit("target tip", effective_base);
    std::fs::remove_file(fixture.directory.join("target.txt")).unwrap();
    fixture.remove_from_index("target.txt");
    std::fs::rename(fixture.directory.join(SOURCE_PATH), fixture.directory.join(RENAMED_PATH))
        .unwrap();
    fixture.remove_from_index(SOURCE_PATH);
    fixture.write_and_stage(RENAMED_PATH, RENAMED_HEAD_CONTENT);
    fixture.repository.set_head_detached(effective_base).unwrap();
    let head = fixture.commit("review head", effective_base);
    let file = checked_review_file_diff(
        fixture.path(),
        &effective_base.to_string(),
        &head.to_string(),
        RENAMED_PATH,
        Some(SOURCE_PATH),
        &|| Ok(()),
    )
    .expect("checked review projection")
    .expect("renamed file");

    assert_eq!(file.old_path.as_deref(), Some(SOURCE_PATH));
    assert_eq!(file.new_path.as_deref(), Some(RENAMED_PATH));
    assert_eq!(file.status, DiffFileStatus::Renamed);
    assert!(!file.hunks.is_empty());
    let context = file.context.expect("immutable review context");
    let DiffTarget::TreeToTree { old_sha, new_sha } = &context.target else {
        panic!("review context must use an immutable tree pair");
    };
    assert_eq!(old_sha, &effective_base.to_string());
    assert_eq!(new_sha, &head.to_string());
    assert_ne!(old_sha, &target_tip.to_string());
}

#[test]
fn checked_projection_uses_the_copy_delta_for_blob_metadata() {
    const SOURCE_LINES: usize = 24;
    const MIN_DIFF_POPULATION: usize = 2;
    let fixture = Fixture::new("review-diff-copy-blob-metadata");
    let original =
        (0..SOURCE_LINES).map(|line| format!("shared line {line}\n")).collect::<String>();
    fixture.write_and_stage(COPY_SOURCE_PATH, original.as_bytes());
    let base = fixture.commit("copy source", fixture.base);
    let modified = format!("{original}source changed\n");
    fixture.write_and_stage(COPY_SOURCE_PATH, modified.as_bytes());
    fixture.write_and_stage(COPIED_PATH, original.as_bytes());
    let head = fixture.commit("copy and modify source", base);
    let evidence =
        exact_tree_to_tree_review_evidence(fixture.path(), &base.to_string(), &head.to_string())
            .expect("review evidence");
    assert!(evidence.len() >= MIN_DIFF_POPULATION);

    let file = checked_review_file_diff(
        fixture.path(),
        &base.to_string(),
        &head.to_string(),
        COPIED_PATH,
        Some(COPY_SOURCE_PATH),
        &|| Ok(()),
    )
    .expect("copy diff")
    .expect("copied file");
    let copied_oid = Oid::hash_object(ObjectType::Blob, original.as_bytes()).expect("copy oid");
    let copied_oid_text = copied_oid.to_string();
    let modified_oid = Oid::hash_object(ObjectType::Blob, modified.as_bytes()).expect("source oid");
    assert_eq!(file.status, DiffFileStatus::Copied);
    assert_eq!(file.old_path.as_deref(), Some(COPY_SOURCE_PATH));
    assert_eq!(file.new_path.as_deref(), Some(COPIED_PATH));
    assert_ne!(copied_oid, modified_oid);
    assert_eq!(
        file.old_blob.as_ref().and_then(|blob| blob.oid.as_deref()),
        Some(copied_oid_text.as_str())
    );
    assert_eq!(
        file.new_blob.as_ref().and_then(|blob| blob.oid.as_deref()),
        Some(copied_oid_text.as_str())
    );
    assert_eq!(file.old_blob.as_ref().map(|blob| blob.bytes), Some(original.len() as u64));
    assert_eq!(file.new_blob.as_ref().map(|blob| blob.bytes), Some(original.len() as u64));
}

#[test]
fn checked_projection_keeps_no_textual_binary_context_unavailable() {
    let fixture = Fixture::new("review-diff-projection-binary");
    fixture.write_and_stage(SOURCE_PATH, &[0, 1, 2]);
    let head = fixture.commit("binary", fixture.base);
    let file = checked_review_file_diff(
        fixture.path(),
        &fixture.base.to_string(),
        &head.to_string(),
        SOURCE_PATH,
        None,
        &|| Ok(()),
    )
    .expect("binary review projection")
    .expect("binary file");

    assert!(file.binary);
    assert!(file.hunks.is_empty());
    assert!(file.context.is_none());
    assert!(file.context_unavailable_reason.is_some());
}

#[test]
fn checked_projection_returns_none_for_absence_and_refuses_invalid_identity() {
    let fixture = Fixture::new("review-diff-projection-identity");
    fixture.write_and_stage(SOURCE_PATH, b"head\n");
    let head = fixture.commit("head", fixture.base);
    assert!(
        checked_review_file_diff(
            fixture.path(),
            &fixture.base.to_string(),
            &head.to_string(),
            "missing.txt",
            None,
            &|| Ok(())
        )
        .expect("missing review file query")
        .is_none()
    );
    assert!(matches!(
        checked_review_file_diff(
            fixture.path(),
            &fixture.base.to_string(),
            &head.to_string(),
            SOURCE_PATH,
            Some("old-source.txt"),
            &|| Ok(())
        ),
        Err(Error::Validation { .. })
    ));
    assert!(matches!(
        checked_review_file_diff(
            fixture.path(),
            "not-an-oid",
            &head.to_string(),
            SOURCE_PATH,
            None,
            &|| Ok(())
        ),
        Err(Error::Validation { .. })
    ));
}

#[test]
fn evidence_resolves_the_requested_commit_objects_and_refuses_invalid_inputs() {
    let fixture = Fixture::new("review-diff-identities");
    fixture.write_and_stage(SOURCE_PATH, b"base\n");
    let base = fixture.commit("base content", fixture.base);
    fixture.write_and_stage(SOURCE_PATH, b"head\n");
    let head = fixture.commit("head content", base);
    let same_tree_different_commit = fixture.commit("same tree", head);

    let exact =
        exact_tree_to_tree_review_evidence(fixture.path(), &base.to_string(), &head.to_string())
            .unwrap();
    let same_tree = exact_tree_to_tree_review_evidence(
        fixture.path(),
        &head.to_string(),
        &same_tree_different_commit.to_string(),
    )
    .unwrap();
    assert_eq!(exact.len(), 1);
    assert!(same_tree.is_empty());
    assert!(matches!(
        exact_tree_to_tree_review_evidence(fixture.path(), "not-an-oid", &head.to_string()),
        Err(Error::Validation { .. })
    ));
    assert!(matches!(
        exact_tree_to_tree_review_evidence(
            fixture.path(),
            "0123456789abcdef0123456789abcdef01234567",
            &head.to_string(),
        ),
        Err(Error::Git { .. })
    ));
    assert!(
        exact_tree_to_tree_review_evidence(
            "/not/a/repository",
            &base.to_string(),
            &head.to_string()
        )
        .is_err()
    );
}

#[test]
fn evidence_accepts_inventory_larger_than_the_previous_file_contract() {
    const LARGE_FILE_COUNT: usize = 3_145;
    let fixture = Fixture::new("review-diff-file-bound");
    for index in 0..LARGE_FILE_COUNT {
        let path = format!("file-{index:04}.txt");
        fixture.write_and_stage(&path, b"content\n");
    }
    let head = fixture.commit("large file inventory", fixture.base);
    let result = exact_tree_to_tree_review_evidence(
        fixture.path(),
        &fixture.base.to_string(),
        &head.to_string(),
    );
    assert_eq!(result.unwrap().len(), LARGE_FILE_COUNT);
}

#[test]
fn evidence_keeps_small_changed_inventory_with_many_unmodified_similarity_sources() {
    let fixture = Fixture::new("review-diff-many-copy-sources");
    for index in 0..=git_engine::REVIEW_SIMILARITY_SOURCE_LIMIT {
        let path = format!("source-{index:04}.txt");
        fixture.write_and_stage(&path, b"source\n");
    }
    fixture.write_and_stage(SOURCE_PATH, b"before\n");
    let base = fixture.commit("sources", fixture.base);
    fixture.write_and_stage(SOURCE_PATH, b"after\n");
    let head = fixture.commit("one change", base);

    let evidence =
        exact_tree_to_tree_review_evidence(fixture.path(), &base.to_string(), &head.to_string())
            .unwrap();

    assert_eq!(evidence.len(), 1);
    assert_eq!(evidence[0].status, DiffFileStatus::Modified);
    assert_eq!(evidence[0].new_path.as_deref(), Some(SOURCE_PATH.as_bytes()));
}

#[test]
fn patch_budget_keeps_every_file_in_inventory_and_marks_only_oversized_body_unavailable() {
    let fixture = Fixture::new("review-diff-patch-bound");
    let oversized = vec![b'x'; MAX_REVIEW_DIFF_PATCH_BYTES + 1];
    fixture.write_and_stage("oversized.txt", &oversized);
    fixture.write_and_stage("small.txt", b"small\n");
    let head = fixture.commit("bounded patch", fixture.base);

    let evidence = exact_tree_to_tree_review_evidence(
        fixture.path(),
        &fixture.base.to_string(),
        &head.to_string(),
    )
    .unwrap();

    assert_eq!(evidence.len(), 2);
    assert!(matches!(
        &evidence
            .iter()
            .find(|file| file.new_path.as_deref() == Some(b"oversized.txt"))
            .unwrap()
            .patch,
        ReviewDiffPatchEvidence::Unavailable { .. }
    ));
    assert!(matches!(
        &evidence.iter().find(|file| file.new_path.as_deref() == Some(b"small.txt")).unwrap().patch,
        ReviewDiffPatchEvidence::Available { .. }
    ));
    assert!(matches!(
        checked_review_file_diff(
            fixture.path(),
            &fixture.base.to_string(),
            &head.to_string(),
            "oversized.txt",
            None,
            &|| Ok(())
        ),
        Err(Error::Diff { .. })
    ));
}

#[test]
fn selected_diff_cancellation_preserves_typed_error_during_line_traversal() {
    const LINE_COUNT: usize = 200;
    const MIN_CALLBACK_POPULATION: usize = 100;
    const CANCELLATION_CALLBACK: usize = 50;
    const QUERY_KEY: &str = "review-diff-cancel";
    const SEQUENCE: u32 = 1;
    const REASON: &str = "superseded";
    let fixture = Fixture::new("review-diff-cancel-during-lines");
    let content = (0..LINE_COUNT).map(|line| format!("line {line}\n")).collect::<String>();
    fixture.write_and_stage(SOURCE_PATH, content.as_bytes());
    let head = fixture.commit("added lines", fixture.base);
    let calls = Cell::new(0);
    let complete = checked_review_file_diff(
        fixture.path(),
        &fixture.base.to_string(),
        &head.to_string(),
        SOURCE_PATH,
        None,
        &|| {
            calls.set(calls.get() + 1);
            Ok(())
        },
    )
    .unwrap()
    .unwrap();
    assert_eq!(complete.hunks.iter().map(|hunk| hunk.lines.len()).sum::<usize>(), LINE_COUNT);
    assert!(calls.get() >= MIN_CALLBACK_POPULATION);
    calls.set(0);
    let cancelled = checked_review_file_diff(
        fixture.path(),
        &fixture.base.to_string(),
        &head.to_string(),
        SOURCE_PATH,
        None,
        &|| {
            calls.set(calls.get() + 1);
            if calls.get() == CANCELLATION_CALLBACK {
                return Err(Error::JobCancelled {
                    query_key: QUERY_KEY.to_owned(),
                    sequence: SEQUENCE,
                    reason: REASON.to_owned(),
                    cause: shared_errors::JobCancellationCause::Other,
                });
            }
            Ok(())
        },
    )
    .unwrap_err();
    assert!(matches!(
        cancelled,
        Error::JobCancelled { query_key, sequence: SEQUENCE, reason, .. }
            if query_key == QUERY_KEY && reason == REASON
    ));
    assert_eq!(calls.get(), CANCELLATION_CALLBACK);
}
