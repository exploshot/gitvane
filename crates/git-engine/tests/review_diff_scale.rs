use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use git_engine::{
    ReviewDiffFileEvidence, ReviewDiffPatchEvidence, checked_review_file_diff,
    exact_tree_to_tree_review_evidence,
};
use git2::{IndexAddOption, Repository, Signature};
use shared_errors::Error;
use shared_types::{DiffFile, DiffHunk, DiffLineOrigin};
use tempfile::TempDir;

const SCALE_FILE_COUNT: usize = 2_000;
const SCALE_FILE_LINES: usize = 50;
const CHANGED_FIRST_LINE: usize = 10;
const CHANGED_LAST_LINE: usize = 29;
const ABSENT_PATH: &str = "src/scale/absent.rs";
const LOOKUP_ROUNDS: usize = 10;

const MIN_SCALE_FILES: usize = 1_500;
const MIN_SCALE_BASE_LINES: usize = 90_000;
const MIN_SCALE_EVIDENCE_LINES: usize = 60_000;
const MAX_LOOKUP_SCALE: Duration = Duration::from_secs(90);
const INVENTORY_FILE_COUNT: usize = 3_145;
const MIN_INVENTORY_FILES: usize = 3_001;

struct Fixture {
    directory: TempDir,
    base_oid: String,
    head_oid: String,
    base_line_count: usize,
}

impl Fixture {
    fn repo_path(&self) -> &str {
        self.directory.path().to_str().expect("fixture path is UTF-8")
    }
}

type ProjectedLine = (DiffLineOrigin, Option<u32>, Option<u32>, String);
type ProjectedHunk = (String, u32, u32, u32, u32, Vec<ProjectedLine>);

fn write_file(root: &Path, path: &str, content: &str) {
    let target = root.join(path);
    fs::create_dir_all(target.parent().expect("fixture file has a parent"))
        .expect("create fixture directory");
    fs::write(target, content).expect("write fixture file");
}

fn commit(repository: &Repository, message: &str) -> String {
    let mut index = repository.index().expect("open fixture index");
    index.add_all(["*"].iter(), IndexAddOption::DEFAULT, None).expect("stage fixture files");
    index.write().expect("write fixture index");
    let tree_oid = index.write_tree().expect("write fixture tree");
    let tree = repository.find_tree(tree_oid).expect("find fixture tree");
    let signature = Signature::now("Fixture", "fixture@example.test").expect("fixture signature");
    let parent = repository
        .head()
        .ok()
        .and_then(|head| head.target())
        .map(|oid| repository.find_commit(oid).expect("find fixture parent"));
    let parents = parent.iter().collect::<Vec<_>>();
    repository
        .commit(Some("HEAD"), &signature, &signature, message, &tree, &parents)
        .expect("commit fixture")
        .to_string()
}

fn scale_path(index: usize) -> String {
    format!("src/scale/file-{index:04}.rs")
}

fn scale_content(index: usize, changed: bool) -> String {
    let mut content = String::new();
    for line in 1..=SCALE_FILE_LINES {
        if (CHANGED_FIRST_LINE..=CHANGED_LAST_LINE).contains(&line) {
            let marker = if changed { "new" } else { "old" };
            content.push_str(&format!("let value_{line} = \"{marker} {index}\";\n"));
        } else {
            content.push_str(&format!("let shared_{line} = {index};\n"));
        }
    }
    content
}

fn fixture() -> Fixture {
    let directory = tempfile::tempdir().expect("create fixture directory");
    let repository = Repository::init(directory.path()).expect("initialize fixture repository");
    let mut base_line_count = 0usize;
    for index in 0..SCALE_FILE_COUNT {
        let content = scale_content(index, false);
        base_line_count += content.bytes().filter(|byte| *byte == b'\n').count();
        write_file(directory.path(), &scale_path(index), &content);
    }
    let base_oid = commit(&repository, "base");
    for index in 0..SCALE_FILE_COUNT {
        write_file(directory.path(), &scale_path(index), &scale_content(index, true));
    }
    let head_oid = commit(&repository, "head");
    Fixture { directory, base_oid, head_oid, base_line_count }
}

fn evidence_line_count(files: &[ReviewDiffFileEvidence]) -> usize {
    files
        .iter()
        .map(|file| match &file.patch {
            ReviewDiffPatchEvidence::Available { hunks } => {
                hunks.iter().map(|hunk| hunk.lines.len()).sum()
            }
            ReviewDiffPatchEvidence::Unavailable { .. } => 0,
        })
        .sum()
}

fn project(hunks: &[DiffHunk]) -> Vec<ProjectedHunk> {
    hunks
        .iter()
        .map(|hunk| {
            (
                hunk.header.clone(),
                hunk.old_start,
                hunk.old_lines,
                hunk.new_start,
                hunk.new_lines,
                hunk.lines
                    .iter()
                    .map(|line| {
                        (line.origin, line.old_lineno, line.new_lineno, line.content.clone())
                    })
                    .collect(),
            )
        })
        .collect()
}

fn selected(fixture: &Fixture, path: &str) -> Option<DiffFile> {
    checked_review_file_diff(
        fixture.repo_path(),
        &fixture.base_oid,
        &fixture.head_oid,
        path,
        None,
        &|| Ok(()),
    )
    .expect("select review file diff")
}

#[test]
fn selects_one_file_out_of_two_thousand_without_materializing_the_whole_patch() {
    let fixture = fixture();
    let evidence = exact_tree_to_tree_review_evidence(
        fixture.repo_path(),
        &fixture.base_oid,
        &fixture.head_oid,
    )
    .expect("collect exact review evidence");
    let evidence_lines = evidence_line_count(&evidence);

    assert!(
        fixture.base_line_count >= MIN_SCALE_BASE_LINES,
        "scale fixture base tree holds {} lines; expected at least {MIN_SCALE_BASE_LINES}",
        fixture.base_line_count
    );
    assert!(
        evidence.len() >= MIN_SCALE_FILES,
        "scale fixture diff holds {} files; expected at least {MIN_SCALE_FILES}",
        evidence.len()
    );
    assert!(
        evidence_lines >= MIN_SCALE_EVIDENCE_LINES,
        "scale fixture diff holds {evidence_lines} patch lines; \
         expected at least {MIN_SCALE_EVIDENCE_LINES}"
    );

    let target = scale_path(SCALE_FILE_COUNT - 1);
    let expected = evidence
        .iter()
        .find(|file| file.new_path.as_deref() == Some(target.as_bytes()))
        .expect("scale fixture diff carries the selected file")
        .compatible_review_diff_file()
        .expect("project the selected file");
    let selected_file = selected(&fixture, &target).expect("selected file is present");

    assert_eq!(project(&selected_file.hunks), project(&expected.file.hunks));
    assert_eq!(selected_file.new_path.as_deref(), Some(target.as_str()));
    assert!(selected(&fixture, ABSENT_PATH).is_none());

    for round in 0..LOOKUP_ROUNDS {
        let path = scale_path(round);
        assert!(selected(&fixture, &path).is_some());
        assert!(selected(&fixture, ABSENT_PATH).is_none());
    }
}

#[test]
fn inventory_streams_more_than_three_thousand_changed_files_without_patches() {
    let directory = tempfile::tempdir().expect("create inventory fixture directory");
    let repository = Repository::init(directory.path()).expect("initialize inventory repository");
    for index in 0..INVENTORY_FILE_COUNT {
        write_file(directory.path(), &scale_path(index), "before\n");
    }
    let base_oid = commit(&repository, "inventory base");
    for index in 0..INVENTORY_FILE_COUNT {
        write_file(directory.path(), &scale_path(index), "after\n");
    }
    let head_oid = commit(&repository, "inventory head");

    let inventory = ReviewDiffFileEvidence::exact_tree_to_tree_review_inventory(
        directory.path().to_str().expect("fixture path is UTF-8"),
        &base_oid,
        &head_oid,
    )
    .expect("collect bounded review inventory");

    assert!(
        inventory.len() >= MIN_INVENTORY_FILES,
        "inventory population is {}; expected at least {MIN_INVENTORY_FILES}",
        inventory.len()
    );
    assert_eq!(inventory.len(), INVENTORY_FILE_COUNT);
    assert!(inventory.iter().all(|file| file.added_lines == 1 && file.deleted_lines == 1));
}

#[test]
#[ignore = "NGG-701: opt-in scale timing measurement"]
fn measures_review_diff_lookup_scale_budget() {
    let fixture = fixture();
    assert!(fixture.base_line_count >= MIN_SCALE_BASE_LINES);
    let started = Instant::now();
    for round in 0..LOOKUP_ROUNDS {
        let path = scale_path(round);
        assert!(selected(&fixture, &path).is_some());
        assert!(selected(&fixture, ABSENT_PATH).is_none());
    }
    let elapsed = started.elapsed();
    assert!(
        elapsed < MAX_LOOKUP_SCALE,
        "{LOOKUP_ROUNDS} present and absent lookups over {SCALE_FILE_COUNT} files took {elapsed:?}; \
         budget is {MAX_LOOKUP_SCALE:?}",
    );
}

#[test]
fn selection_still_refuses_a_previous_path_that_the_diff_does_not_carry() {
    let fixture = fixture();
    let target = scale_path(0);
    let error = checked_review_file_diff(
        fixture.repo_path(),
        &fixture.base_oid,
        &fixture.head_oid,
        &target,
        Some(ABSENT_PATH),
        &|| Ok(()),
    )
    .expect_err("a previous path the diff does not carry is refused");

    match error {
        Error::Validation { reason } => {
            assert_eq!(reason, "review diff previous path does not match the selected file");
        }
        other => panic!("unexpected error: {other:?}"),
    }
}

const ISOLATED_CARD_PATH: &str = "card[1].txt";
const UNRELATED_SUBTREE: &str = "src/scale";
const LOOSE_OBJECT_PREFIX_LENGTH: usize = 2;
const CARD_DIFF_BUDGET: Duration = Duration::from_millis(80);
const SMALL_CARD_LINE_LIMIT: usize = 400;

#[test]
fn small_card_diff_does_not_traverse_unrelated_large_subtrees() {
    let fixture = fixture();
    let (base_oid, head_oid, unrelated_objects) = {
        let repository = Repository::open(fixture.directory.path()).expect("open repository");
        write_file(fixture.directory.path(), ISOLATED_CARD_PATH, "before\n");
        let base_oid = commit(&repository, "card base");
        for index in 0..SCALE_FILE_COUNT {
            write_file(fixture.directory.path(), &scale_path(index), &scale_content(index, false));
        }
        write_file(fixture.directory.path(), ISOLATED_CARD_PATH, "after\n");
        let head_oid = commit(&repository, "card head");
        let unrelated_objects = [&base_oid, &head_oid].map(|oid| {
            let tree = repository
                .find_commit(git2::Oid::from_str(oid).expect("commit oid"))
                .expect("find commit")
                .tree()
                .expect("commit tree");
            let entry = tree.get_path(Path::new(UNRELATED_SUBTREE)).expect("unrelated subtree");
            let subtree = repository.find_tree(entry.id()).expect("find unrelated subtree");
            assert!(subtree.len() >= MIN_SCALE_FILES);
            let name = entry.id().to_string();
            let (prefix, suffix) = name.split_at(LOOSE_OBJECT_PREFIX_LENGTH);
            repository.path().join("objects").join(prefix).join(suffix)
        });
        (base_oid, head_oid, unrelated_objects)
    };
    for object in unrelated_objects {
        assert!(object.is_file());
        fs::remove_file(object).expect("make unrelated subtree inaccessible");
    }
    let diff = checked_review_file_diff(
        fixture.repo_path(),
        &base_oid,
        &head_oid,
        ISOLATED_CARD_PATH,
        None,
        &|| Ok(()),
    )
    .expect("card must not read unrelated subtrees")
    .expect("selected card diff");
    assert_eq!(diff.new_path.as_deref(), Some(ISOLATED_CARD_PATH));
    let lines: usize = diff.hunks.iter().map(|hunk| hunk.lines.len()).sum();
    assert!(lines > 0 && lines < SMALL_CARD_LINE_LIMIT);
    assert!(exact_tree_to_tree_review_evidence(fixture.repo_path(), &base_oid, &head_oid).is_err());
}

#[test]
#[ignore = "NGG-939: opt-in card-read timing measurement"]
fn measures_small_card_diff_budget_without_traversing_unrelated_large_subtrees() {
    let fixture = fixture();
    let (base_oid, head_oid, unrelated_objects) = {
        let repository = Repository::open(fixture.directory.path()).expect("open repository");
        write_file(fixture.directory.path(), ISOLATED_CARD_PATH, "before\n");
        let base_oid = commit(&repository, "card base");
        for index in 0..SCALE_FILE_COUNT {
            write_file(fixture.directory.path(), &scale_path(index), &scale_content(index, false));
        }
        write_file(fixture.directory.path(), ISOLATED_CARD_PATH, "after\n");
        let head_oid = commit(&repository, "card head");
        let unrelated_objects = [&base_oid, &head_oid].map(|oid| {
            let tree = repository
                .find_commit(git2::Oid::from_str(oid).expect("commit oid"))
                .expect("find commit")
                .tree()
                .expect("commit tree");
            let entry = tree.get_path(Path::new(UNRELATED_SUBTREE)).expect("unrelated subtree");
            let subtree = repository.find_tree(entry.id()).expect("find unrelated subtree");
            assert!(subtree.len() >= MIN_SCALE_FILES);
            let name = entry.id().to_string();
            let (prefix, suffix) = name.split_at(LOOSE_OBJECT_PREFIX_LENGTH);
            repository.path().join("objects").join(prefix).join(suffix)
        });
        (base_oid, head_oid, unrelated_objects)
    };
    for object in unrelated_objects {
        assert!(object.is_file());
        fs::remove_file(object).expect("make unrelated subtree inaccessible");
    }
    let started = Instant::now();
    let diff = checked_review_file_diff(
        fixture.repo_path(),
        &base_oid,
        &head_oid,
        ISOLATED_CARD_PATH,
        None,
        &|| Ok(()),
    )
    .expect("card must not read unrelated subtrees")
    .expect("selected card diff");
    let elapsed = started.elapsed();
    assert_eq!(diff.new_path.as_deref(), Some(ISOLATED_CARD_PATH));
    let lines: usize = diff.hunks.iter().map(|hunk| hunk.lines.len()).sum();
    assert!(lines > 0 && lines < SMALL_CARD_LINE_LIMIT);
    assert!(elapsed <= CARD_DIFF_BUDGET, "small card took {elapsed:?}");
    assert!(exact_tree_to_tree_review_evidence(fixture.repo_path(), &base_oid, &head_oid).is_err());
}
