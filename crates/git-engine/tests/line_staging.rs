use std::os::unix::fs::MetadataExt;
use std::path::Path;

use git2::{Repository, Signature};
use shared_errors::Error;
use shared_types::{DiffHunk, DiffLineOrigin, HunkLineSelection, HunkSelection};

const FILE: &str = "selected.txt";
const SENTINEL: &str = "sentinel.txt";
const OLD: &[u8] = b"first\nold-a\nmiddle\nold-b\nlast\n";
const NEW: &[u8] = b"first\nnew-a\nmiddle\nnew-b\nlast\n";
const FIRST_CHANGED: &[u8] = b"first\nnew-a\nmiddle\nold-b\nlast\n";
const SECOND_CHANGED: &[u8] = b"first\nold-a\nmiddle\nnew-b\nlast\n";

type Operation = fn(&str, &HunkSelection) -> Result<(), Error>;

struct Fixture {
    directory: tempfile::TempDir,
    repo: Repository,
}

impl Fixture {
    fn new(old: &[u8], new: &[u8]) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let repo = Repository::init(directory.path()).unwrap();
        repo.config().unwrap().set_bool("core.autocrlf", false).unwrap();
        let fixture = Self { directory, repo };
        fixture.write(old);
        std::fs::write(fixture.directory.path().join(SENTINEL), b"sentinel\xff\r\n").unwrap();
        git_engine::stage_file(fixture.path(), FILE).unwrap();
        git_engine::stage_file(fixture.path(), SENTINEL).unwrap();
        let mut index = fixture.repo.index().unwrap();
        index.read(true).unwrap();
        let tree = fixture.repo.find_tree(index.write_tree().unwrap()).unwrap();
        let author = Signature::now("Test", "test@example.test").unwrap();
        fixture.repo.commit(Some("HEAD"), &author, &author, "base", &tree, &[]).unwrap();
        drop(tree);
        fixture.write(new);
        fixture
    }

    fn path(&self) -> &str {
        self.directory.path().to_str().unwrap()
    }

    fn write(&self, bytes: &[u8]) {
        std::fs::write(self.directory.path().join(FILE), bytes).unwrap();
    }

    fn workdir(&self) -> Vec<u8> {
        std::fs::read(self.directory.path().join(FILE)).unwrap()
    }

    fn index(&self) -> Vec<u8> {
        let mut index = self.repo.index().unwrap();
        index.read(true).unwrap();
        let entry = index.get_path(Path::new(FILE), 0).unwrap();
        self.repo.find_blob(entry.id).unwrap().content().to_vec()
    }

    fn tree(&self) -> git2::Oid {
        let mut index = self.repo.index().unwrap();
        index.read(true).unwrap();
        index.write_tree().unwrap()
    }

    fn hunk(&self, staged: bool) -> DiffHunk {
        let files = if staged {
            git_engine::diff_index_to_head(self.path()).unwrap()
        } else {
            git_engine::diff_workdir_to_index(self.path()).unwrap()
        };
        assert!(!files.is_empty(), "diff population");
        let file = files.iter().find(|file| file.new_path.as_deref() == Some(FILE)).unwrap();
        assert!(!file.hunks.is_empty(), "hunk population");
        file.hunks[0].clone()
    }

    fn select(&self, staged: bool, contents: &[&[u8]]) -> HunkSelection {
        let hunk = self.hunk(staged);
        let indices: Vec<u32> = hunk
            .lines
            .iter()
            .enumerate()
            .filter(|(_, line)| {
                line.origin != DiffLineOrigin::Context
                    && contents.contains(&line.raw_content.as_slice())
            })
            .map(|(index, _)| u32::try_from(index).unwrap())
            .collect();
        assert!(!indices.is_empty(), "selected line population");
        assert_eq!(indices.len(), contents.len(), "every requested changed line exists");
        let mut selection = hunk.selection.unwrap();
        selection.lines = HunkLineSelection::Lines { line_indices: indices };
        selection
    }

    fn assert_refused(&self, selection: &HunkSelection, operation: Operation) -> Error {
        let before = std::fs::read(self.repo.path().join("index")).unwrap();
        let workdir = self.workdir();
        let error = operation(self.path(), selection).expect_err("invalid selection rejected");
        assert_eq!(std::fs::read(self.repo.path().join("index")).unwrap(), before);
        assert_eq!(self.workdir(), workdir);
        error
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let mut index = self.repo.index().unwrap();
        index.read(true).unwrap();
        assert!(index.len() >= 2, "selected and sentinel entry population");
        let sentinel = index.get_path(Path::new(SENTINEL), 0).unwrap();
        assert_eq!(self.repo.find_blob(sentinel.id).unwrap().content(), b"sentinel\xff\r\n");
        assert_eq!(
            std::fs::read(self.directory.path().join(SENTINEL)).unwrap(),
            b"sentinel\xff\r\n"
        );
    }
}

#[test]
fn subset_then_complement_matches_whole_hunk_tree() {
    let fixture = Fixture::new(OLD, NEW);
    let first = fixture.select(false, &[b"old-a\n", b"new-a\n"]);
    git_engine::stage_hunk(fixture.path(), &first).unwrap();
    assert_eq!(fixture.index(), FIRST_CHANGED);
    assert_eq!(fixture.workdir(), NEW);
    let rest = fixture.select(false, &[b"old-b\n", b"new-b\n"]);
    git_engine::stage_hunk(fixture.path(), &rest).unwrap();
    assert_eq!(fixture.index(), NEW);
    let whole = Fixture::new(OLD, NEW);
    let selection = whole.hunk(false).selection.unwrap();
    assert_eq!(selection.lines, HunkLineSelection::WholeHunk);
    git_engine::stage_hunk(whole.path(), &selection).unwrap();
    assert_eq!(fixture.tree(), whole.tree());
}

#[test]
fn unstage_subset_leaves_complement_and_worktree_diff_visible() {
    let fixture = Fixture::new(OLD, NEW);
    git_engine::stage_file(fixture.path(), FILE).unwrap();
    let selection = fixture.select(true, &[b"old-a\n", b"new-a\n"]);
    git_engine::unstage_hunk(fixture.path(), &selection).unwrap();
    assert_eq!(fixture.index(), SECOND_CHANGED);
    assert_eq!(fixture.workdir(), NEW);
    let unstaged = fixture.hunk(false);
    assert!(unstaged.lines.len() >= 2, "remaining unstaged line population");
    assert!(unstaged.lines.iter().any(|line| line.raw_content == b"new-a\n"));
}

#[test]
fn discard_subset_leaves_complement_and_index_untouched() {
    let fixture = Fixture::new(OLD, NEW);
    let index = std::fs::read(fixture.repo.path().join("index")).unwrap();
    let selection = fixture.select(false, &[b"old-a\n", b"new-a\n"]);
    git_engine::discard_hunk(fixture.path(), &selection).unwrap();
    assert_eq!(fixture.workdir(), SECOND_CHANGED);
    assert_eq!(std::fs::read(fixture.repo.path().join("index")).unwrap(), index);
}

#[test]
fn selected_line_discard_replaces_the_worktree_inode() {
    let fixture = Fixture::new(OLD, NEW);
    let path = fixture.directory.path().join(FILE);
    let before = std::fs::metadata(&path).unwrap().ino();
    let selection = fixture.select(false, &[b"old-a\n", b"new-a\n"]);

    git_engine::discard_hunk(fixture.path(), &selection).unwrap();

    assert_ne!(std::fs::metadata(path).unwrap().ino(), before);
    assert_eq!(fixture.workdir(), SECOND_CHANGED);
}

#[test]
fn whole_hunk_discard_replaces_the_worktree_inode() {
    let original: &[u8] = b"start\nold\nend\n";
    let edited: &[u8] = b"start\nnew\nend\n";
    let fixture = Fixture::new(original, edited);
    let path = fixture.directory.path().join(FILE);
    let before = std::fs::metadata(&path).unwrap().ino();
    let selection = fixture.hunk(false).selection.unwrap();

    git_engine::discard_hunk(fixture.path(), &selection).unwrap();

    assert_ne!(std::fs::metadata(path).unwrap().ino(), before);
    assert_eq!(fixture.workdir(), original);
}

#[test]
fn individual_addition_and_deletion_have_independent_semantics() {
    let fixture = Fixture::new(b"start\nold\nend\n", b"start\nnew\nend\n");
    let addition = fixture.select(false, &[b"new\n"]);
    git_engine::stage_hunk(fixture.path(), &addition).unwrap();
    assert_eq!(fixture.index(), b"start\nold\nnew\nend\n");
    let deletion = fixture.select(false, &[b"old\n"]);
    git_engine::stage_hunk(fixture.path(), &deletion).unwrap();
    assert_eq!(fixture.index(), b"start\nnew\nend\n");
}

fn byte_round_trip(old: &[u8], new: &[u8], partial: &[u8], discarded: &[u8], chosen: &[&[u8]]) {
    let fixture = Fixture::new(old, new);
    let selection = fixture.select(false, chosen);
    git_engine::stage_hunk(fixture.path(), &selection).unwrap();
    assert_eq!(fixture.index(), partial);
    assert_eq!(fixture.workdir(), new);
    let selection = fixture.select(true, chosen);
    git_engine::unstage_hunk(fixture.path(), &selection).unwrap();
    assert_eq!(fixture.index(), old);
    let selection = fixture.select(false, chosen);
    git_engine::discard_hunk(fixture.path(), &selection).unwrap();
    assert_eq!(fixture.workdir(), discarded);
    assert_eq!(fixture.index(), old);
}

#[test]
fn line_selection_preserves_crlf_and_non_utf8_bytes() {
    byte_round_trip(
        b"start\xff\r\nold\xfe\r\nend\r\nold-b\r\n",
        b"start\xff\r\nnew\xfd\r\nend\r\nnew-b\r\n",
        b"start\xff\r\nnew\xfd\r\nend\r\nold-b\r\n",
        b"start\xff\r\nold\xfe\r\nend\r\nnew-b\r\n",
        &[b"old\xfe\r\n", b"new\xfd\r\n"],
    );
}

#[test]
fn line_selection_preserves_missing_final_newline() {
    byte_round_trip(
        b"old-a\nfirst\nold\xff",
        b"new-a\nfirst\nnew\xfe",
        b"old-a\nfirst\nnew\xfe",
        b"new-a\nfirst\nold\xff",
        &[b"old\xff", b"new\xfe"],
    );
}

#[test]
fn line_selection_cannot_concatenate_unterminated_lines() {
    let fixture = Fixture::new(b"old", b"new");
    let selection = fixture.select(false, &[b"new"]);
    assert!(matches!(
        fixture.assert_refused(&selection, git_engine::stage_hunk),
        Error::Validation { .. }
    ));
}

#[test]
fn context_empty_duplicate_and_out_of_range_lines_are_rejected() {
    let fixture = Fixture::new(OLD, NEW);
    let hunk = fixture.hunk(false);
    let context =
        hunk.lines.iter().position(|line| line.origin == DiffLineOrigin::Context).unwrap();
    let addition =
        hunk.lines.iter().position(|line| line.origin == DiffLineOrigin::Addition).unwrap();
    let cases = [
        vec![],
        vec![u32::try_from(context).unwrap()],
        vec![u32::try_from(addition).unwrap(); 2],
        vec![u32::try_from(hunk.lines.len()).unwrap()],
        vec![u32::MAX],
    ];
    for indices in cases {
        let mut selection = hunk.selection.clone().unwrap();
        selection.lines = HunkLineSelection::Lines { line_indices: indices };
        assert!(matches!(
            fixture.assert_refused(&selection, git_engine::stage_hunk),
            Error::Validation { .. }
        ));
        assert!(matches!(
            fixture.assert_refused(&selection, git_engine::discard_hunk),
            Error::Validation { .. }
        ));
    }
}

#[test]
fn stale_line_selection_refuses_stage_and_discard_without_writes() {
    let fixture = Fixture::new(OLD, NEW);
    let selection = fixture.select(false, &[b"old-a\n", b"new-a\n"]);
    fixture.write(b"concurrently changed\n");
    for operation in [git_engine::stage_hunk as Operation, git_engine::discard_hunk] {
        assert!(matches!(
            fixture.assert_refused(&selection, operation),
            Error::Staging { operation: "validate_selection", .. }
        ));
    }
}

#[test]
fn stale_index_line_selection_refuses_unstage_without_writes() {
    let fixture = Fixture::new(OLD, NEW);
    git_engine::stage_file(fixture.path(), FILE).unwrap();
    let selection = fixture.select(true, &[b"old-a\n", b"new-a\n"]);
    fixture.write(b"concurrent index update\n");
    git_engine::stage_file(fixture.path(), FILE).unwrap();
    assert!(matches!(
        fixture.assert_refused(&selection, git_engine::unstage_hunk),
        Error::Staging { operation: "validate_selection", .. }
    ));
}

#[test]
fn line_selection_is_bound_to_its_comparison_target() {
    let fixture = Fixture::new(OLD, NEW);
    let selection = fixture.select(false, &[b"old-a\n", b"new-a\n"]);
    assert!(matches!(
        fixture.assert_refused(&selection, git_engine::unstage_hunk),
        Error::Staging { operation: "validate_selection", .. }
    ));
}

#[test]
fn partial_selection_preserves_other_hunks() {
    let old: String = (0..30).map(|line| format!("line-{line}\n")).collect();
    let new = old.replace("line-1\n", "changed-1\n").replace("line-28\n", "changed-28\n");
    let fixture = Fixture::new(old.as_bytes(), new.as_bytes());
    let selection = fixture.select(false, &[b"line-1\n", b"changed-1\n"]);
    git_engine::stage_hunk(fixture.path(), &selection).unwrap();
    assert_eq!(fixture.index(), old.replace("line-1\n", "changed-1\n").as_bytes());
    assert_eq!(fixture.workdir(), new.as_bytes());
}

#[test]
fn pure_insertion_into_empty_regular_file_is_selectable() {
    let fixture = Fixture::new(b"", b"first\nsecond\n");
    let selection = fixture.select(false, &[b"first\n"]);
    git_engine::stage_hunk(fixture.path(), &selection).unwrap();
    assert_eq!(fixture.index(), b"first\n");
    assert_eq!(fixture.workdir(), b"first\nsecond\n");
}

#[test]
fn partial_deletion_to_empty_regular_file_is_selectable() {
    let fixture = Fixture::new(b"first\nsecond\n", b"");
    let selection = fixture.select(false, &[b"first\n"]);
    git_engine::stage_hunk(fixture.path(), &selection).unwrap();
    assert_eq!(fixture.index(), b"second\n");
    assert_eq!(fixture.workdir(), b"");
}

const ADJACENT_OLD: &[u8] = b"start\nold20\nold21\nend\n";
const ADJACENT_NEW: &[u8] = b"start\nedit20\nedit21\nend\n";
const ADJACENT_FIRST: &[u8] = b"start\nedit20\nold21\nend\n";
const ADJACENT_SECOND: &[u8] = b"start\nold20\nedit21\nend\n";

#[test]
fn adjacent_replacement_stages_in_its_original_row_then_complement() {
    let fixture = Fixture::new(ADJACENT_OLD, ADJACENT_NEW);
    let selection = fixture.select(false, &[b"old20\n", b"edit20\n"]);
    assert_eq!(selection.lines, HunkLineSelection::Lines { line_indices: vec![1, 3] });
    git_engine::stage_hunk(fixture.path(), &selection).unwrap();
    assert_eq!(fixture.index(), ADJACENT_FIRST);
    assert_eq!(fixture.workdir(), ADJACENT_NEW);
    let complement = fixture.select(false, &[b"old21\n", b"edit21\n"]);
    git_engine::stage_hunk(fixture.path(), &complement).unwrap();
    assert_eq!(fixture.index(), ADJACENT_NEW);
}

#[test]
fn adjacent_replacement_unstage_preserves_unselected_row_order() {
    let fixture = Fixture::new(ADJACENT_OLD, ADJACENT_NEW);
    git_engine::stage_file(fixture.path(), FILE).unwrap();
    let selection = fixture.select(true, &[b"old20\n", b"edit20\n"]);
    git_engine::unstage_hunk(fixture.path(), &selection).unwrap();
    assert_eq!(fixture.index(), ADJACENT_SECOND);
    assert_eq!(fixture.workdir(), ADJACENT_NEW);
}

#[test]
fn adjacent_replacement_discard_preserves_unselected_row_order() {
    let fixture = Fixture::new(ADJACENT_OLD, ADJACENT_NEW);
    let before = std::fs::read(fixture.repo.path().join("index")).unwrap();
    let selection = fixture.select(false, &[b"old20\n", b"edit20\n"]);
    git_engine::discard_hunk(fixture.path(), &selection).unwrap();
    assert_eq!(fixture.workdir(), ADJACENT_SECOND);
    assert_eq!(std::fs::read(fixture.repo.path().join("index")).unwrap(), before);
}

#[test]
fn second_adjacent_replacement_keeps_the_first_original_row() {
    let fixture = Fixture::new(ADJACENT_OLD, ADJACENT_NEW);
    let selection = fixture.select(false, &[b"old21\n", b"edit21\n"]);
    git_engine::stage_hunk(fixture.path(), &selection).unwrap();
    assert_eq!(fixture.index(), ADJACENT_SECOND);
    assert_eq!(fixture.workdir(), ADJACENT_NEW);
}

#[test]
fn adjacent_replacements_preserve_bytes_with_unequal_change_block_lengths() {
    byte_round_trip(
        b"start\xff\r\nold20\xfe\r\nold21\r\nend",
        b"start\xff\r\nedit20\xfd\r\nedit21\r\nextra\r\nend",
        b"start\xff\r\nedit20\xfd\r\nold21\r\nend",
        b"start\xff\r\nold20\xfe\r\nedit21\r\nextra\r\nend",
        &[b"old20\xfe\r\n", b"edit20\xfd\r\n"],
    );
}
