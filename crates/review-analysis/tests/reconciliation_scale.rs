use git_engine::{
    ReviewDiffFileEvidence, ReviewDiffLineOrigin, ReviewDiffPatchEvidence,
    exact_tree_to_tree_review_evidence,
};
use git2::Repository;
use review_analysis::{
    ProviderPatchCoverage, ProviderReviewCandidateSource, ProviderReviewCapture,
    ProviderReviewFence, ProviderReviewFile, ProviderReviewFileStatus, reconcile_review_capture,
};
use shared_types::{ReviewAnalysisScope, ReviewFileLineCoverage, provider::ProviderKind};
use tempfile::TempDir;
use test_support::{commit_worktree as commit, write_file};

const SEED_PATH: &str = "src/seed.rs";
const WIDE_FILE_COUNT: usize = 625;
const WIDE_FILE_LINES: usize = 209;
const PROVIDER_PAGE_SIZE: usize = 100;
const MIN_WIDE_FILES: usize = 600;
const MIN_WIDE_LINES: usize = 130_000;

struct Fixture {
    directory: TempDir,
    base_oid: String,
    head_oid: String,
}

impl Fixture {
    fn repo_path(&self) -> &str {
        self.directory.path().to_str().expect("fixture path is UTF-8")
    }
}

struct RenderedPatch {
    bytes: Vec<u8>,
    hunk_count: usize,
    line_count: usize,
}

fn render_patch(file: &ReviewDiffFileEvidence) -> RenderedPatch {
    let ReviewDiffPatchEvidence::Available { hunks } = &file.patch else {
        panic!("local evidence patch is unavailable");
    };
    let mut bytes = Vec::new();
    let mut line_count = 0usize;
    for hunk in hunks {
        bytes.extend_from_slice(&hunk.raw_header);
        for line in &hunk.lines {
            let origin = match line.origin {
                ReviewDiffLineOrigin::Context => b' ',
                ReviewDiffLineOrigin::Addition => b'+',
                ReviewDiffLineOrigin::Deletion => b'-',
                ReviewDiffLineOrigin::ContextNoNewline
                | ReviewDiffLineOrigin::AdditionNoNewline
                | ReviewDiffLineOrigin::DeletionNoNewline => {
                    panic!("scale fixture must not emit a no-newline marker")
                }
            };
            bytes.push(origin);
            bytes.extend_from_slice(&line.raw_content);
            line_count += 1;
        }
    }
    RenderedPatch { bytes, hunk_count: hunks.len(), line_count }
}

fn capture_files(fixture: &Fixture, files: Vec<ProviderReviewFile>) -> ProviderReviewCapture {
    let fence = ProviderReviewFence {
        target_repository_id: "repository-1".to_string(),
        target_ref: "main".to_string(),
        target_tip_oid: fixture.base_oid.clone(),
        head_oid: fixture.head_oid.clone(),
    };
    ProviderReviewCapture {
        scope: ReviewAnalysisScope {
            provider_kind: ProviderKind::GitHub,
            provider_account_id: "account-1".to_string(),
            provider_repository_id: "repository-1".to_string(),
            pull_request_id: "pull-request-1".to_string(),
            base_oid: fixture.base_oid.clone(),
            head_oid: fixture.head_oid.clone(),
        },
        candidate_base_oid: fixture.base_oid.clone(),
        candidate_source: ProviderReviewCandidateSource::GithubPinnedCompare,
        before: fence.clone(),
        after: fence,
        complete_inventory: true,
        expected_file_count: files.len(),
        observed_file_count: files.len(),
        terminal_page_observed: true,
        prefer_local: false,
        files,
    }
}

fn evidence_path(file: &ReviewDiffFileEvidence) -> String {
    let path =
        file.new_path.as_ref().or(file.old_path.as_ref()).expect("local evidence carries a path");
    String::from_utf8(path.clone()).expect("local evidence path is UTF-8")
}

fn wide_path(index: usize) -> String {
    format!("src/wide/file-{index:04}.rs")
}

fn wide_content(index: usize) -> String {
    let mut content = String::new();
    for line in 1..=WIDE_FILE_LINES {
        content.push_str(&format!("wide {index} {line}\n"));
    }
    content
}

fn wide_fixture() -> Fixture {
    let directory = tempfile::tempdir().expect("create fixture directory");
    let repository = Repository::init(directory.path()).expect("initialize fixture repository");
    write_file(directory.path(), SEED_PATH, "seed\n");
    let base_oid = commit(&repository, "base");
    for index in 0..WIDE_FILE_COUNT {
        write_file(directory.path(), &wide_path(index), &wide_content(index));
    }
    let head_oid = commit(&repository, "head");
    Fixture { directory, base_oid, head_oid }
}

#[test]
fn a_single_provider_page_over_six_hundred_files_degrades_the_unlisted_files() {
    let fixture = wide_fixture();
    let evidence = exact_tree_to_tree_review_evidence(
        fixture.repo_path(),
        &fixture.base_oid,
        &fixture.head_oid,
    )
    .expect("collect exact review evidence");

    assert!(
        evidence.len() >= MIN_WIDE_FILES,
        "wide fixture holds {} files; expected at least {MIN_WIDE_FILES}",
        evidence.len()
    );

    let mut paged = Vec::new();
    let mut total_lines = 0usize;
    for (index, file) in evidence.iter().enumerate() {
        let patch = render_patch(file);
        total_lines += patch.line_count;
        if index >= PROVIDER_PAGE_SIZE {
            continue;
        }
        let path = evidence_path(file);
        paged.push(ProviderReviewFile {
            collector_id: format!("{index}:{path}"),
            path,
            previous_path: None,
            status: ProviderReviewFileStatus::Added,
            patch: Some(patch.bytes),
            coverage: ProviderPatchCoverage::Complete {
                hunk_count: patch.hunk_count,
                line_count: patch.line_count,
            },
        });
    }

    assert_eq!(paged.len(), PROVIDER_PAGE_SIZE);
    assert!(
        total_lines >= MIN_WIDE_LINES,
        "wide fixture holds {total_lines} patch lines; expected at least {MIN_WIDE_LINES}"
    );

    let reconciled = reconcile_review_capture(fixture.repo_path(), capture_files(&fixture, paged))
        .expect("a single provider page reconciles against the whole local diff");

    assert_eq!(reconciled.proof.file_count, evidence.len());
    assert_eq!(reconciled.inventory.files.len(), evidence.len());
    assert_eq!(reconciled.proof.corroborated_file_count, PROVIDER_PAGE_SIZE);
    assert_eq!(reconciled.proof.divergent_file_count, 0);
    assert_eq!(reconciled.proof.provider_only_file_count, 0);
    assert_eq!(reconciled.proof.complete_patch_file_count, evidence.len());
    assert!(
        reconciled
            .inventory
            .files
            .iter()
            .all(|file| file.line_coverage == ReviewFileLineCoverage::Complete)
    );
}
