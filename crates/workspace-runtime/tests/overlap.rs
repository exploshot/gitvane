use std::path::{Path, PathBuf};

use git2::{Repository, WorktreeAddOptions};
use shared_errors::Error;
use shared_types::{
    OverlapRelation, Stack, StackEdge, StackId, StackNode, StackProvenance, Worktree,
};
use workspace_runtime::overlap::OverlapIndex;

const FILE: &str = "tracked.txt";
const BASE: &str = "one\ntwo\nthree\nfour\n";
const FIRST: &str = "changed\ntwo\nthree\nfour\n";
const LAST: &str = "one\ntwo\nthree\nchanged\n";
const SHIFTED: &str = "inserted\none\nchanged\nthree\nfour\n";
const SECOND: &str = "one\nchanged\nthree\nfour\n";
const INSERT_AFTER_SECOND: &str = "one\ntwo\ninserted\nthree\nfour\n";
const EDIT_ACROSS_INSERTION: &str = "one\nchanged\nchanged\nfour\n";
const SHARED: &str = "shared\ntwo\nthree\nfour\n";
const SHARED_LEFT: &str = "shared\ntwo\nchanged\nfour\n";
const SHARED_RIGHT: &str = "shared\ntwo\nthree\nchanged\n";
const RENAMED: &str = "renamed.txt";
const BRANCHES: [&str; 3] = ["left", "right", "join"];
const CANCELLATION_CHECKPOINT: usize = 4;

struct Fixture {
    _directory: tempfile::TempDir,
    main: PathBuf,
    paths: Vec<PathBuf>,
}

impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let main = directory.path().join("main");
        let repository = Repository::init(&main).unwrap();
        std::fs::write(main.join(FILE), BASE).unwrap();
        let mut index = repository.index().unwrap();
        index.add_path(Path::new(FILE)).unwrap();
        index.write().unwrap();
        let tree = repository.find_tree(index.write_tree().unwrap()).unwrap();
        let signature = git2::Signature::now("Test", "test@example.invalid").unwrap();
        let base = repository
            .commit(Some("refs/heads/main"), &signature, &signature, "base", &tree, &[])
            .unwrap();
        repository.set_head("refs/heads/main").unwrap();
        let commit = repository.find_commit(base).unwrap();
        let mut paths = Vec::new();
        for branch_name in BRANCHES {
            let branch = repository.branch(branch_name, &commit, false).unwrap();
            let path = directory.path().join(branch_name);
            let mut options = WorktreeAddOptions::new();
            options.reference(Some(branch.get()));
            repository.worktree(branch_name, &path, Some(&options)).unwrap();
            paths.push(path);
        }
        Self { _directory: directory, main, paths }
    }

    fn worktrees(&self) -> Vec<Worktree> {
        let all = git_engine::list_worktrees(self.main.to_str().unwrap()).unwrap();
        let selected: Vec<_> = all
            .into_iter()
            .filter(|record| {
                record.branch_name.as_deref().is_some_and(|branch| BRANCHES.contains(&branch))
            })
            .collect();
        assert_eq!(selected.len(), BRANCHES.len());
        selected
    }

    fn edit(&self, branch: &str, content: &str) {
        let path = self
            .paths
            .iter()
            .find(|path| path.file_name().and_then(|name| name.to_str()) == Some(branch))
            .unwrap();
        std::fs::write(path.join(FILE), content).unwrap();
    }
}

fn stack(edges: &[(&str, &str)]) -> Stack {
    Stack {
        id: StackId::new("overlap-test".to_owned()),
        repository_identity: "test".to_owned(),
        trunk_branch: "main".to_owned(),
        display_name: None,
        schema_version: shared_types::STACK_SCHEMA_VERSION,
        provenance: StackProvenance::Native {},
        nodes: BRANCHES
            .iter()
            .map(|branch| StackNode {
                branch_name: (*branch).to_owned(),
                tip_oid: String::new(),
                provider_binding: None,
            })
            .collect(),
        edges: edges
            .iter()
            .map(|(child, parent)| StackEdge {
                child_branch: (*child).to_owned(),
                parent_branch: (*parent).to_owned(),
                fork_oid: String::new(),
                primary: true,
            })
            .collect(),
        native_chain_overrides: Vec::new(),
        frozen_branches: Vec::new(),
    }
}

#[test]
fn sibling_overlap_is_once_per_pair_and_generation() {
    let fixture = Fixture::new();
    fixture.edit("left", FIRST);
    fixture.edit("right", FIRST);
    let selected: Vec<_> = fixture
        .worktrees()
        .into_iter()
        .filter(|record| record.branch_name.as_deref() != Some("join"))
        .collect();
    assert_eq!(selected.len(), 2);
    let mut index = OverlapIndex::default();
    let stacks = [stack(&[("left", "main"), ("right", "main")])];
    let first = index.assess_overlaps(fixture.main.to_str().unwrap(), &selected, &stacks).unwrap();
    let second = index.assess_overlaps(fixture.main.to_str().unwrap(), &selected, &stacks).unwrap();
    assert_eq!(first.overlaps.len(), 1);
    assert!(!first.generation.is_empty());
    assert_eq!(first, second);
    assert_eq!(first.overlaps[0].path, FILE);
    assert_eq!(first.overlaps[0].relation, OverlapRelation::Sibling);
}

#[test]
fn overlap_assessment_stops_between_worktrees_when_superseded() {
    let fixture = Fixture::new();
    let worktrees = fixture.worktrees();
    assert_eq!(worktrees.len(), BRANCHES.len());
    let mut checkpoints = 0;
    let result = OverlapIndex::default().assess_overlaps_with_checkpoint(
        fixture.main.to_str().unwrap(),
        &worktrees,
        &[],
        || {
            checkpoints += 1;
            if checkpoints >= CANCELLATION_CHECKPOINT {
                Err(Error::ReviewAnalysisCancelled)
            } else {
                Ok(())
            }
        },
    );
    assert!(matches!(result, Err(Error::ReviewAnalysisCancelled)));
    assert_eq!(checkpoints, CANCELLATION_CHECKPOINT);
}

#[test]
fn insertion_after_second_line_does_not_overlap_second_line_edit() {
    let fixture = Fixture::new();
    fixture.edit("left", INSERT_AFTER_SECOND);
    fixture.edit("right", SECOND);
    let selected: Vec<_> = fixture
        .worktrees()
        .into_iter()
        .filter(|record| record.branch_name.as_deref() != Some("join"))
        .collect();
    assert_eq!(selected.len(), 2);
    let report = OverlapIndex::default()
        .assess_overlaps(fixture.main.to_str().unwrap(), &selected, &[])
        .unwrap();
    assert!(report.overlaps.is_empty());
}

#[test]
fn insertion_overlaps_edit_across_both_anchor_sides() {
    let fixture = Fixture::new();
    fixture.edit("left", INSERT_AFTER_SECOND);
    fixture.edit("right", EDIT_ACROSS_INSERTION);
    let selected: Vec<_> = fixture
        .worktrees()
        .into_iter()
        .filter(|record| record.branch_name.as_deref() != Some("join"))
        .collect();
    assert_eq!(selected.len(), 2);
    let report = OverlapIndex::default()
        .assess_overlaps(fixture.main.to_str().unwrap(), &selected, &[])
        .unwrap();
    assert_eq!(report.overlaps.len(), 1);
}

#[test]
fn insertions_at_the_same_anchor_overlap() {
    let fixture = Fixture::new();
    fixture.edit("left", INSERT_AFTER_SECOND);
    fixture.edit("right", INSERT_AFTER_SECOND);
    let selected: Vec<_> = fixture
        .worktrees()
        .into_iter()
        .filter(|record| record.branch_name.as_deref() != Some("join"))
        .collect();
    assert_eq!(selected.len(), 2);
    let report = OverlapIndex::default()
        .assess_overlaps(fixture.main.to_str().unwrap(), &selected, &[])
        .unwrap();
    assert_eq!(report.overlaps.len(), 1);
}

#[test]
fn nonintersecting_lines_produce_no_overlap() {
    let fixture = Fixture::new();
    fixture.edit("left", FIRST);
    fixture.edit("right", LAST);
    let selected: Vec<_> = fixture
        .worktrees()
        .into_iter()
        .filter(|record| record.branch_name.as_deref() != Some("join"))
        .collect();
    assert_eq!(selected.len(), 2);
    let report = OverlapIndex::default()
        .assess_overlaps(
            fixture.main.to_str().unwrap(),
            &selected,
            &[stack(&[("left", "main"), ("right", "main")])],
        )
        .unwrap();
    assert!(report.overlaps.is_empty());
}

#[test]
fn edits_with_shared_hunk_context_do_not_overlap() {
    let fixture = Fixture::new();
    fixture.edit("left", FIRST);
    fixture.edit("right", SECOND);
    let selected: Vec<_> = fixture
        .worktrees()
        .into_iter()
        .filter(|record| record.branch_name.as_deref() != Some("join"))
        .collect();
    assert_eq!(selected.len(), 2);
    let report = OverlapIndex::default()
        .assess_overlaps(fixture.main.to_str().unwrap(), &selected, &[])
        .unwrap();
    assert!(report.overlaps.is_empty());
}

#[test]
fn pairwise_merge_base_excludes_commits_shared_by_two_of_three_worktrees() {
    let fixture = Fixture::new();
    let repository = Repository::open(&fixture.main).unwrap();
    std::fs::write(fixture.main.join(FILE), SHARED).unwrap();
    let mut index = repository.index().unwrap();
    index.add_path(Path::new(FILE)).unwrap();
    index.write().unwrap();
    let tree = repository.find_tree(index.write_tree().unwrap()).unwrap();
    let parent = repository.head().unwrap().peel_to_commit().unwrap();
    let signature = git2::Signature::now("Test", "test@example.invalid").unwrap();
    let shared = repository
        .commit(Some("refs/heads/main"), &signature, &signature, "shared", &tree, &[&parent])
        .unwrap();
    for branch in ["left", "right"] {
        repository
            .find_reference(&format!("refs/heads/{branch}"))
            .unwrap()
            .set_target(shared, "shared base")
            .unwrap();
        fixture.edit(branch, SHARED);
        let path = fixture.paths.iter().find(|path| path.file_name().unwrap() == branch).unwrap();
        let worktree = Repository::open(path).unwrap();
        let mut index = worktree.index().unwrap();
        index.add_path(Path::new(FILE)).unwrap();
        index.write().unwrap();
    }
    fixture.edit("left", SHARED_LEFT);
    fixture.edit("right", SHARED_RIGHT);
    let selected = fixture.worktrees();
    assert_eq!(selected.len(), BRANCHES.len());
    let report = OverlapIndex::default()
        .assess_overlaps(fixture.main.to_str().unwrap(), &selected, &[])
        .unwrap();
    assert!(report.overlaps.is_empty());
}

#[test]
fn insertion_above_shared_edit_intersects_in_base_coordinates() {
    let fixture = Fixture::new();
    fixture.edit("left", SHIFTED);
    fixture.edit("right", SECOND);
    let selected: Vec<_> = fixture
        .worktrees()
        .into_iter()
        .filter(|record| record.branch_name.as_deref() != Some("join"))
        .collect();
    assert_eq!(selected.len(), 2);
    let report = OverlapIndex::default()
        .assess_overlaps(fixture.main.to_str().unwrap(), &selected, &[])
        .unwrap();
    assert_eq!(report.overlaps.len(), 1);
    assert!(report.overlaps[0].left_ranges.iter().any(|range| range.start <= 2 && range.end > 2));
    assert!(report.overlaps[0].right_ranges.iter().any(|range| range.start <= 2 && range.end > 2));
}

#[test]
fn rename_matches_peer_editing_the_original_path() {
    let fixture = Fixture::new();
    let left = fixture.paths.iter().find(|path| path.file_name().unwrap() == "left").unwrap();
    std::fs::rename(left.join(FILE), left.join(RENAMED)).unwrap();
    let repository = Repository::open(left).unwrap();
    let mut index = repository.index().unwrap();
    index.remove_path(Path::new(FILE)).unwrap();
    index.add_path(Path::new(RENAMED)).unwrap();
    index.write().unwrap();
    fixture.edit("right", SECOND);
    let selected: Vec<_> = fixture
        .worktrees()
        .into_iter()
        .filter(|record| record.branch_name.as_deref() != Some("join"))
        .collect();
    assert_eq!(selected.len(), 2);
    let report = OverlapIndex::default()
        .assess_overlaps(fixture.main.to_str().unwrap(), &selected, &[])
        .unwrap();
    assert_eq!(report.overlaps.len(), 1);
    assert_eq!(report.overlaps[0].path, FILE);
    assert!(report.overlaps[0].whole_file);
}

#[test]
fn parent_child_and_join_edges_cover_both_parents() {
    let fixture = Fixture::new();
    for branch in BRANCHES {
        fixture.edit(branch, FIRST);
    }
    let selected = fixture.worktrees();
    assert_eq!(selected.len(), 3);
    let report = OverlapIndex::default()
        .assess_overlaps(
            fixture.main.to_str().unwrap(),
            &selected,
            &[stack(&[("left", "main"), ("right", "left"), ("join", "left"), ("join", "right")])],
        )
        .unwrap();
    assert_eq!(report.overlaps.len(), 3);
    assert!(report.overlaps.iter().all(|overlap| overlap.path == FILE));
    assert_eq!(
        report
            .overlaps
            .iter()
            .filter(|overlap| overlap.relation == OverlapRelation::JoinParent)
            .count(),
        2,
    );
    assert_eq!(
        report
            .overlaps
            .iter()
            .filter(|overlap| overlap.relation == OverlapRelation::ParentChild)
            .count(),
        1,
    );
}

#[test]
fn vanished_worktree_is_unavailable_while_other_pair_is_evaluated() {
    let fixture = Fixture::new();
    for branch in BRANCHES {
        fixture.edit(branch, FIRST);
    }
    let selected = fixture.worktrees();
    assert_eq!(selected.len(), 3);
    let vanished = fixture.paths.iter().find(|path| path.file_name().unwrap() == "join").unwrap();
    std::fs::remove_dir_all(vanished).unwrap();
    let report = OverlapIndex::default()
        .assess_overlaps(
            fixture.main.to_str().unwrap(),
            &selected,
            &[stack(&[("left", "main"), ("right", "main"), ("join", "left"), ("join", "right")])],
        )
        .unwrap();
    assert_eq!(report.unavailable.len(), 1);
    assert_eq!(report.overlaps.len(), 1);
}

#[test]
fn existing_worktree_that_cannot_open_is_unavailable_without_losing_other_pair() {
    let fixture = Fixture::new();
    for branch in BRANCHES {
        fixture.edit(branch, FIRST);
    }
    let selected = fixture.worktrees();
    assert_eq!(selected.len(), 3);
    let broken = fixture.paths.iter().find(|path| path.file_name().unwrap() == "join").unwrap();
    std::fs::write(broken.join(".git"), "invalid git directory\n").unwrap();
    let report = OverlapIndex::default()
        .assess_overlaps(fixture.main.to_str().unwrap(), &selected, &[])
        .unwrap();
    assert_eq!(report.unavailable.len(), 1);
    assert_eq!(report.unavailable[0].owner, broken.to_str().unwrap());
    assert_eq!(report.overlaps.len(), 1);
}

#[test]
fn three_worktree_index_reports_one_bounded_entry_per_owner() {
    let fixture = Fixture::new();
    for branch in BRANCHES {
        fixture.edit(branch, FIRST);
    }
    let selected = fixture.worktrees();
    assert_eq!(selected.len(), 3);
    let owner = fixture.paths.iter().find(|path| path.file_name().unwrap() == "join").unwrap();
    for index in 0..=git_engine::MAX_OVERLAP_FILES {
        std::fs::write(owner.join(format!("z-added-{index}.txt")), "new\n").unwrap();
    }
    let report = OverlapIndex::default()
        .assess_overlaps(fixture.main.to_str().unwrap(), &selected, &[])
        .unwrap();
    assert_eq!(report.overlaps.len(), 3);
    assert_eq!(report.truncated.len(), 1);
    assert_eq!(report.truncated[0].owner, owner.to_str().unwrap());
    assert!(report.truncated[0].files);
}

#[test]
fn unregistered_worktree_outside_repository_is_refused() {
    let fixture = Fixture::new();
    let mut selected = fixture.worktrees();
    assert_eq!(selected.len(), 3);
    selected[0].path = fixture._directory.path().join("outside").to_str().unwrap().to_owned();
    let result =
        OverlapIndex::default().assess_overlaps(fixture.main.to_str().unwrap(), &selected, &[]);
    assert!(matches!(result, Err(Error::Validation { .. })));
}
