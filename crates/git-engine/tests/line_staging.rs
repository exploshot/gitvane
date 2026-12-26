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

fn discard_hunk_unit(path: &str, selection: &HunkSelection) -> Result<(), Error> {
    git_engine::discard_hunk(path, selection, false).map(|_| ())
}

struct Fixture {
    directory: tempfile::TempDir,
    repo: Repository,
}

impl Fixture {
    fn new(old: &[u8], new: &[u8]) -> Self {
        let (directory, repo) = test_support::repository();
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
            git_engine::get_diff(self.path(), &shared_types::DiffTarget::IndexToHead).unwrap()
        } else {
            git_engine::get_diff(self.path(), &shared_types::DiffTarget::WorkdirToIndex).unwrap()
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
    git_engine::discard_hunk(fixture.path(), &selection, false).unwrap();
    assert_eq!(fixture.workdir(), SECOND_CHANGED);
    assert_eq!(std::fs::read(fixture.repo.path().join("index")).unwrap(), index);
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
    git_engine::discard_hunk(fixture.path(), &selection, false).unwrap();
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
fn stale_line_selection_refuses_stage_and_discard_without_writes() {
    let fixture = Fixture::new(OLD, NEW);
    let selection = fixture.select(false, &[b"old-a\n", b"new-a\n"]);
    fixture.write(b"concurrently changed\n");
    for operation in [git_engine::stage_hunk as Operation, discard_hunk_unit] {
        assert!(matches!(fixture.assert_refused(&selection, operation), Error::StaleHunkSelection));
    }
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
fn adjacent_replacement_discard_preserves_unselected_row_order() {
    let fixture = Fixture::new(ADJACENT_OLD, ADJACENT_NEW);
    let before = std::fs::read(fixture.repo.path().join("index")).unwrap();
    let selection = fixture.select(false, &[b"old20\n", b"edit20\n"]);
    git_engine::discard_hunk(fixture.path(), &selection, false).unwrap();
    assert_eq!(fixture.workdir(), ADJACENT_SECOND);
    assert_eq!(std::fs::read(fixture.repo.path().join("index")).unwrap(), before);
}

const FRESH: &str = "fresh.txt";

fn selected(path: &str, staged: bool, contents: &[&[u8]]) -> HunkSelection {
    let target = if staged {
        shared_types::DiffTarget::IndexToHead
    } else {
        shared_types::DiffTarget::WorkdirToIndex
    };
    let file = git_engine::get_diff_file(path, &target, FRESH).unwrap();
    assert!(!file.hunks.is_empty(), "hunk population");
    let indices: Vec<u32> = (0_u32..)
        .zip(&file.hunks[0].lines)
        .filter(|(_, line)| contents.contains(&line.raw_content.as_slice()))
        .map(|(index, _)| index)
        .collect();
    assert_eq!(indices.len(), contents.len(), "every requested line exists");
    let mut selection = file.hunks[0].selection.clone().unwrap();
    selection.lines = HunkLineSelection::Lines { line_indices: indices };
    selection
}

fn entry(repo: &Repository) -> Option<(u32, Vec<u8>)> {
    let mut index = repo.index().unwrap();
    index.read(true).unwrap();
    index
        .get_path(Path::new(FRESH), 0)
        .map(|entry| (entry.mode, repo.find_blob(entry.id).unwrap().content().to_vec()))
}

fn repository_with_base() -> (tempfile::TempDir, Repository) {
    let (directory, repo) = test_support::repository();
    repo.config().unwrap().set_bool("core.autocrlf", false).unwrap();
    test_support::write_and_stage(&repo, SENTINEL, b"sentinel\n");
    test_support::commit_all(&repo, "base", None);
    (directory, repo)
}

#[test]
fn lines_of_an_untracked_file_are_staged_and_unstaged_again() {
    use std::os::unix::fs::PermissionsExt;

    let (directory, repo) = repository_with_base();
    let path = directory.path().to_str().unwrap();
    let file = directory.path().join(FRESH);
    std::fs::write(&file, b"one\ntwo\nthree\n").unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();

    let chosen = selected(path, false, &[b"one\n", b"three\n"]);
    git_engine::stage_hunk(path, &chosen).unwrap();
    assert_eq!(entry(&repo), Some((0o100755, b"one\nthree\n".to_vec())));

    git_engine::unstage_hunk(path, &selected(path, true, &[b"one\n"])).unwrap();
    assert_eq!(entry(&repo), Some((0o100755, b"three\n".to_vec())));

    git_engine::unstage_hunk(path, &selected(path, true, &[b"three\n"])).unwrap();
    assert_eq!(entry(&repo), None);
    assert_eq!(std::fs::read(&file).unwrap(), b"one\ntwo\nthree\n");
}

#[test]
fn lines_of_a_deleted_file_are_staged_as_removed() {
    let (directory, repo) = repository_with_base();
    let path = directory.path().to_str().unwrap();
    test_support::write_and_stage(&repo, FRESH, b"one\ntwo\n");
    test_support::commit_all(&repo, "fresh", Some(repo.head().unwrap().target().unwrap()));
    std::fs::remove_file(directory.path().join(FRESH)).unwrap();

    git_engine::stage_hunk(path, &selected(path, false, &[b"one\n"])).unwrap();
    assert_eq!(entry(&repo), Some((0o100644, b"two\n".to_vec())));

    git_engine::stage_hunk(path, &selected(path, false, &[b"two\n"])).unwrap();
    assert_eq!(entry(&repo), None);

    git_engine::unstage_hunk(path, &selected(path, true, &[b"two\n"])).unwrap();
    assert_eq!(entry(&repo), Some((0o100644, b"two\n".to_vec())));
}

#[test]
fn a_deleted_file_behind_a_link_to_outside_leaves_other_parts_stageable() {
    let (directory, repo) = repository_with_base();
    let path = directory.path().to_str().unwrap();
    std::fs::create_dir(directory.path().join("assets")).unwrap();
    test_support::write_and_stage(&repo, "assets/a", b"inside\n");
    test_support::write_and_stage(&repo, FRESH, b"one\n");
    test_support::commit_all(&repo, "assets", Some(repo.head().unwrap().target().unwrap()));
    let outside = tempfile::tempdir().unwrap();
    std::fs::remove_dir_all(directory.path().join("assets")).unwrap();
    std::os::unix::fs::symlink(outside.path(), directory.path().join("assets")).unwrap();
    std::fs::write(directory.path().join(FRESH), b"one\ntwo\n").unwrap();

    git_engine::stage_hunk(path, &selected(path, false, &[b"two\n"])).unwrap();

    assert_eq!(entry(&repo), Some((0o100644, b"one\ntwo\n".to_vec())));
}

#[test]
fn a_part_of_a_new_file_is_not_executable_without_file_modes() {
    use std::os::unix::fs::PermissionsExt;

    let (directory, repo) = repository_with_base();
    repo.config().unwrap().set_bool("core.filemode", false).unwrap();
    let path = directory.path().to_str().unwrap();
    let file = directory.path().join(FRESH);
    std::fs::write(&file, b"one\ntwo\n").unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();

    git_engine::stage_hunk(path, &selected(path, false, &[b"one\n"])).unwrap();

    assert_eq!(entry(&repo), Some((0o100644, b"one\n".to_vec())));
}

#[test]
fn staged_lines_of_an_intent_to_add_file_are_no_longer_only_intended() {
    let (directory, repo) = repository_with_base();
    let path = directory.path().to_str().unwrap();
    std::fs::write(directory.path().join(FRESH), b"one\ntwo\n").unwrap();
    let paths = [FRESH.to_owned()];
    let mut policy = git_engine::SystemIndexLockWait;
    git_engine::intent_to_add_paths_with_retry(path, &paths, &mut policy, || Ok(())).unwrap();

    git_engine::stage_hunk(path, &selected(path, false, &[b"one\n"])).unwrap();

    let mut index = repo.index().unwrap();
    index.read(true).unwrap();
    let staged = index.get_path(Path::new(FRESH), 0).unwrap();
    let intended = git2::IndexEntryExtendedFlag::INTENT_TO_ADD.bits();
    assert_eq!(staged.flags_extended & intended, 0);
    assert_eq!(entry(&repo), Some((0o100644, b"one\n".to_vec())));
}
