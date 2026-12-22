use crate::common;
use std::path::Path;

use common::{commit_all, scratch_repo_path};
use git2::{Oid, Repository};
use shared_errors::Error;
use shared_types::{DiffFileStatus, DiffTarget};

use git_engine::{
    MAX_REVIEW_DIFF_PATCH_BYTES, ReviewDiffLineOrigin, ReviewDiffPatchEvidence,
    checked_review_file_diff, exact_tree_to_tree_review_evidence,
};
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
