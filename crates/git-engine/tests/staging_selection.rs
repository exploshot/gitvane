use std::collections::BTreeMap;
use std::path::Path;
use std::time::{Duration, SystemTime};

use git2::{Repository, Signature};
use shared_types::HunkSelection;

struct Fixture {
    directory: tempfile::TempDir,
    repo: Repository,
    selected: String,
}

type Files = BTreeMap<String, Vec<u8>>;

const STAGED_SENTINEL_AGE: Duration = Duration::from_secs(60);

impl Fixture {
    fn new(selected: &str, old: &[u8], new: &[u8]) -> Self {
        let directory = tempfile::tempdir().expect("fixture directory");
        let repo = Repository::init(directory.path()).expect("repository");
        let fixture = Self { directory, repo, selected: selected.to_string() };
        fixture.write(selected, old);
        fixture.write("unselected.txt", b"original sentinel\n");
        fixture.stage(selected);
        fixture.stage("unselected.txt");
        {
            let tree_id = fixture.repo.index().unwrap().write_tree().unwrap();
            let tree = fixture.repo.find_tree(tree_id).unwrap();
            let author = Signature::now("Test", "test@example.test").unwrap();
            fixture.repo.commit(Some("HEAD"), &author, &author, "base", &tree, &[]).unwrap();
        }
        fixture.write("unselected.txt", b"staged sentinel\xff\r\n");
        fixture.backdate("unselected.txt");
        fixture.stage("unselected.txt");
        fixture.write("unselected.txt", b"unstaged sentinel\xfe");
        fixture.write("untracked.txt", b"untracked sentinel\xfd");
        fixture.write(selected, new);
        fixture
    }

    fn path(&self) -> &str {
        self.directory.path().to_str().unwrap()
    }

    fn write(&self, path: &str, bytes: &[u8]) {
        std::fs::write(self.directory.path().join(path), bytes).unwrap();
    }

    fn backdate(&self, path: &str) {
        std::fs::File::options()
            .write(true)
            .open(self.directory.path().join(path))
            .unwrap()
            .set_modified(SystemTime::now() - STAGED_SENTINEL_AGE)
            .unwrap();
    }

    fn stage(&self, path: &str) {
        let mut index = self.repo.index().unwrap();
        index.add_path(Path::new(path)).unwrap();
        index.write().unwrap();
    }

    fn selection(&self, staged: bool) -> HunkSelection {
        let files = if staged {
            git_engine::diff_index_to_head(self.path()).unwrap()
        } else {
            git_engine::diff_workdir_to_index(self.path()).unwrap()
        };
        assert!(!files.is_empty(), "diff population");
        let file = files
            .iter()
            .find(|file| {
                file.new_path.as_deref() == Some(&self.selected)
                    || file.old_path.as_deref() == Some(&self.selected)
            })
            .unwrap();
        assert!(!file.hunks.is_empty(), "selected hunk population");
        file.hunks[0].selection.clone().unwrap()
    }

    fn index_content(&self, path: &str) -> Vec<u8> {
        let mut index = self.repo.index().unwrap();
        index.read(true).unwrap();
        let entry = index.get_path(Path::new(path), 0).unwrap();
        self.repo.find_blob(entry.id).unwrap().content().to_vec()
    }

    fn worktree(&self) -> Files {
        let files: Files = std::fs::read_dir(self.directory.path())
            .unwrap()
            .map(|entry| {
                let entry = entry.unwrap();
                let path = entry.path();
                (entry.file_name().into_string().unwrap(), path)
            })
            .filter(|(name, _)| name != ".git")
            .map(|(name, path)| {
                let content = if std::fs::symlink_metadata(&path).unwrap().is_symlink() {
                    std::fs::read_link(path).unwrap().as_os_str().as_encoded_bytes().to_vec()
                } else {
                    std::fs::read(path).unwrap()
                };
                (name, content)
            })
            .collect();
        assert!(!files.is_empty(), "worktree population");
        files
    }

    fn index_entries(&self) -> Files {
        let mut index = self.repo.index().unwrap();
        index.read(true).unwrap();
        assert!(!index.is_empty(), "index population");
        index
            .iter()
            .map(|entry| {
                let data = format!(
                    "{:?}",
                    (
                        entry.id,
                        entry.mode,
                        entry.flags,
                        entry.flags_extended,
                        entry.ctime.seconds(),
                        entry.ctime.nanoseconds(),
                        entry.mtime.seconds(),
                        entry.mtime.nanoseconds(),
                        (entry.dev, entry.ino, entry.uid, entry.gid, entry.file_size),
                    )
                )
                .into_bytes();
                (String::from_utf8(entry.path).unwrap(), data)
            })
            .collect()
    }

    fn unselected(&self) -> (Files, Files) {
        let mut files = self.worktree();
        files.remove(&self.selected);
        let mut entries = self.index_entries();
        entries.remove(&self.selected);
        assert!(!files.is_empty(), "unselected worktree population");
        assert!(!entries.is_empty(), "unselected index population");
        (files, entries)
    }

    fn repository_files(&self) -> Files {
        let mut directories = vec![self.repo.path().to_path_buf()];
        let mut files = Files::new();
        while let Some(directory) = directories.pop() {
            for entry in std::fs::read_dir(directory).unwrap() {
                let entry = entry.unwrap();
                if entry.file_type().unwrap().is_dir() {
                    directories.push(entry.path());
                } else {
                    files.insert(
                        entry.path().to_str().unwrap().to_string(),
                        std::fs::read(entry.path()).unwrap(),
                    );
                }
            }
        }
        assert!(!files.is_empty(), "repository file population");
        files
    }

    fn assert_refused(&self, selection: &HunkSelection, operation: Operation) {
        let repository_files = self.repository_files();
        let files = self.worktree();
        let index = std::fs::read(self.repo.path().join("index")).unwrap();
        let entries = self.index_entries();
        let unselected = self.unselected();
        let error = operation(self.path(), selection).expect_err("selection must be refused");
        assert!(matches!(
            error,
            shared_errors::Error::StaleHunkSelection
                | shared_errors::Error::Staging { operation: "unsupported_partial", .. }
                | shared_errors::Error::Validation { .. }
        ));
        assert_eq!(self.repository_files(), repository_files);
        assert_eq!(self.worktree(), files);
        assert_eq!(std::fs::read(self.repo.path().join("index")).unwrap(), index);
        assert_eq!(self.index_entries(), entries);
        assert_eq!(self.unselected(), unselected);
    }
}

type Operation = fn(&str, &HunkSelection) -> Result<(), shared_errors::Error>;

fn round_trip(name: &str, old: &[u8], new: &[u8]) {
    let fixture = Fixture::new(name, old, new);
    let untouched = fixture.unselected();
    let worktree = fixture.worktree();
    let selection = fixture.selection(false);
    git_engine::stage_hunk(fixture.path(), &selection).unwrap();
    assert_eq!(fixture.index_content(name), new);
    assert_eq!(fixture.worktree(), worktree);
    assert_eq!(fixture.unselected(), untouched);
    let selection = fixture.selection(true);
    git_engine::unstage_hunk(fixture.path(), &selection).unwrap();
    assert_eq!(fixture.index_content(name), old);
    assert_eq!(fixture.worktree(), worktree);
    assert_eq!(fixture.unselected(), untouched);
    let selection = fixture.selection(false);
    let index = std::fs::read(fixture.repo.path().join("index")).unwrap();
    git_engine::discard_hunk(fixture.path(), &selection).unwrap();
    assert_eq!(std::fs::read(fixture.directory.path().join(name)).unwrap(), old);
    assert_eq!(std::fs::read(fixture.repo.path().join("index")).unwrap(), index);
    assert_eq!(fixture.unselected(), untouched);
}

#[test]
fn single_file_diff_selection_round_trips_through_partial_staging() {
    let fixture = Fixture::new("selected.txt", b"before\n", b"after\n");
    let workdir = git_engine::get_diff_file(
        fixture.path(),
        &shared_types::DiffTarget::WorkdirToIndex,
        "selected.txt",
    )
    .unwrap();
    assert!(!workdir.hunks.is_empty());
    let selection = workdir.hunks[0].selection.as_ref().unwrap();
    git_engine::stage_hunk(fixture.path(), selection).unwrap();
    assert_eq!(fixture.index_content("selected.txt"), b"after\n");
    let staged = git_engine::get_diff_file(
        fixture.path(),
        &shared_types::DiffTarget::IndexToHead,
        "selected.txt",
    )
    .unwrap();
    assert!(!staged.hunks.is_empty());
    let selection = staged.hunks[0].selection.as_ref().unwrap();
    git_engine::unstage_hunk(fixture.path(), selection).unwrap();
    assert_eq!(fixture.index_content("selected.txt"), b"before\n");
}

#[test]
fn selection_preserves_non_utf8_bytes() {
    round_trip("bytes.txt", b"before\xff\n", b"after\xfe\n");
}

#[test]
fn selection_preserves_crlf_bytes() {
    round_trip("crlf.txt", b"first\r\nold\r\n", b"first\r\nnew\r\n");
}

#[test]
fn selection_preserves_missing_final_newline_bytes() {
    round_trip("eof.txt", b"first\nold\xff", b"first\nnew\xfe");
}

#[test]
fn selection_preserves_literal_filename_bytes() {
    round_trip("space quote\" back\\ dollar$;`&[ab]*?.txt", b"old\n", b"new\n");
}

fn discard_bytes(name: &str, old: &[u8], new: &[u8]) {
    let fixture = Fixture::new(name, old, new);
    let untouched = fixture.unselected();
    let entries = fixture.index_entries();
    let index = std::fs::read(fixture.repo.path().join("index")).unwrap();
    let selection = fixture.selection(false);
    git_engine::discard_hunk(fixture.path(), &selection).unwrap();
    assert_eq!(std::fs::read(fixture.directory.path().join(name)).unwrap(), old);
    assert_eq!(std::fs::read(fixture.repo.path().join("index")).unwrap(), index);
    assert_eq!(fixture.index_entries(), entries);
    assert_eq!(fixture.unselected(), untouched);
}

#[test]
fn discard_preserves_literal_filename_bytes_without_staging() {
    discard_bytes("space quote\" back\\ dollar$;`&[ab]*?.txt", b"old\n", b"new\n");
}

#[test]
fn discard_preserves_non_utf8_bytes_without_staging() {
    discard_bytes("bytes.txt", b"before\xff\n", b"after\xfe\n");
}

#[test]
fn discard_preserves_crlf_bytes_without_staging() {
    discard_bytes("crlf.txt", b"first\r\nold\r\n", b"first\r\nnew\r\n");
}

#[test]
fn discard_preserves_missing_final_newline_bytes_without_staging() {
    discard_bytes("eof.txt", b"first\nold\xff", b"first\nnew\xfe");
}

#[test]
fn unstage_preserves_literal_filename_bytes_without_discard() {
    let fixture = Fixture::new("literal\\[ab]*?.txt", b"old\n", b"new\n");
    fixture.write("literal[ab]*?.txt", b"neighbor\n");
    fixture.stage("literal[ab]*?.txt");
    fixture.stage(&fixture.selected);
    let untouched = fixture.unselected();
    let worktree = fixture.worktree();
    let selection = fixture.selection(true);
    git_engine::unstage_hunk(fixture.path(), &selection).unwrap();
    assert_eq!(fixture.index_content(&fixture.selected), b"old\n");
    assert_eq!(fixture.worktree(), worktree);
    assert_eq!(fixture.unselected(), untouched);
}

#[test]
fn selection_rejects_stale_index_for_all_operations() {
    let fixture = Fixture::new("selected.txt", b"old\n", b"new\n");
    let workdir_selection = fixture.selection(false);
    fixture.stage(&fixture.selected);
    let index_selection = fixture.selection(true);
    fixture.write("unselected.txt", b"concurrent stage\n");
    fixture.stage("unselected.txt");
    fixture.assert_refused(&workdir_selection, git_engine::stage_hunk);
    fixture.assert_refused(&workdir_selection, git_engine::discard_hunk);
    fixture.assert_refused(&index_selection, git_engine::unstage_hunk);
}

#[test]
fn selection_rejects_stale_workdir_for_all_operations() {
    let fixture = Fixture::new("selected.txt", b"old\n", b"new\n");
    fixture.stage(&fixture.selected);
    let index_selection = fixture.selection(true);
    fixture.write(&fixture.selected, b"newer\n");
    let workdir_selection = fixture.selection(false);
    fixture.write(&fixture.selected, b"concurrent edit\n");
    fixture.assert_refused(&workdir_selection, git_engine::stage_hunk);
    fixture.assert_refused(&workdir_selection, git_engine::discard_hunk);
    fixture.assert_refused(&index_selection, git_engine::unstage_hunk);
}

#[test]
fn selection_rejects_tampering_and_wrong_target() {
    let fixture = Fixture::new("selected.txt", b"old\n", b"new\n");
    let selection = fixture.selection(false);
    fixture.assert_refused(&selection, git_engine::unstage_hunk);
    let mut forged = selection;
    let replacement = if forged.id.starts_with('0') { "1" } else { "0" };
    forged.id.replace_range(..1, replacement);
    fixture.assert_refused(&forged, git_engine::stage_hunk);
    fixture.assert_refused(&forged, git_engine::discard_hunk);
    fixture.assert_refused(&forged, git_engine::unstage_hunk);
}

#[test]
fn selection_enforces_payload_limit_and_rejects_content_fields() {
    let fixture = Fixture::new("selected.txt", b"old\n", b"new\n");
    let untouched = fixture.unselected();
    let mut selection = fixture.selection(false);
    selection.id.push('0');
    fixture.assert_refused(&selection, git_engine::stage_hunk);
    let payload = serde_json::json!({ "id": fixture.selection(false).id, "content": "forged" });
    assert!(serde_json::from_value::<HunkSelection>(payload).is_err());
    assert_eq!(fixture.unselected(), untouched);
}

#[test]
fn selection_refuses_binary_without_mutation() {
    let fixture = Fixture::new("selected.txt", b"old\n", b"new\n");
    let selection = fixture.selection(false);
    fixture.write(&fixture.selected, b"binary\0new\xff");
    let untouched = fixture.unselected();
    let files = git_engine::diff_workdir_to_index(fixture.path()).unwrap();
    assert!(!files.is_empty());
    let file =
        files.iter().find(|file| file.new_path.as_deref() == Some(&fixture.selected)).unwrap();
    assert!(file.binary);
    assert!(file.hunks.is_empty());
    fixture.assert_refused(&selection, git_engine::stage_hunk);
    fixture.assert_refused(&selection, git_engine::discard_hunk);
    assert_eq!(fixture.unselected(), untouched);
}

#[test]
fn selection_refuses_new_and_deleted_files_without_mutation() {
    let mut fixture = Fixture::new("selected.txt", b"old\n", b"new\n");
    fixture.write("added.txt", b"added\n");
    fixture.selected = "added.txt".into();
    fixture.assert_refused(&fixture.selection(false), git_engine::stage_hunk);
    fixture.assert_refused(&fixture.selection(false), git_engine::discard_hunk);
    fixture.stage(&fixture.selected);
    fixture.assert_refused(&fixture.selection(true), git_engine::unstage_hunk);
    fixture.selected = "selected.txt".into();
    std::fs::remove_file(fixture.directory.path().join(&fixture.selected)).unwrap();
    fixture.assert_refused(&fixture.selection(false), git_engine::stage_hunk);
    fixture.assert_refused(&fixture.selection(false), git_engine::discard_hunk);
    let mut index = fixture.repo.index().unwrap();
    index.remove_path(Path::new(&fixture.selected)).unwrap();
    index.write().unwrap();
    fixture.assert_refused(&fixture.selection(true), git_engine::unstage_hunk);
}

#[test]
fn selection_refuses_rename_without_mutation() {
    let mut fixture = Fixture::new("selected.txt", b"old\n", b"new\n");
    std::fs::rename(
        fixture.directory.path().join(&fixture.selected),
        fixture.directory.path().join("renamed.txt"),
    )
    .unwrap();
    fixture.assert_refused(&fixture.selection(false), git_engine::stage_hunk);
    let mut index = fixture.repo.index().unwrap();
    index.remove_path(Path::new(&fixture.selected)).unwrap();
    index.add_path(Path::new("renamed.txt")).unwrap();
    index.write().unwrap();
    fixture.assert_refused(&fixture.selection(true), git_engine::unstage_hunk);
    fixture.selected = "renamed.txt".into();
    fixture.assert_refused(&fixture.selection(true), git_engine::unstage_hunk);
}

#[cfg(unix)]
#[test]
fn selection_refuses_symlink_without_mutation() {
    let fixture = Fixture::new("selected.txt", b"old\n", b"new\n");
    let selection = fixture.selection(false);
    std::fs::remove_file(fixture.directory.path().join(&fixture.selected)).unwrap();
    std::os::unix::fs::symlink("unselected.txt", fixture.directory.path().join(&fixture.selected))
        .unwrap();
    fixture.assert_refused(&selection, git_engine::stage_hunk);
    fixture.assert_refused(&selection, git_engine::discard_hunk);
    fixture.stage(&fixture.selected);
    std::fs::remove_file(fixture.directory.path().join(&fixture.selected)).unwrap();
    std::os::unix::fs::symlink("untracked.txt", fixture.directory.path().join(&fixture.selected))
        .unwrap();
    fixture.assert_refused(&fixture.selection(false), git_engine::stage_hunk);
    fixture.assert_refused(&fixture.selection(false), git_engine::discard_hunk);
}

#[test]
fn unstage_file_uses_literal_path_and_preserves_matching_neighbor() {
    let fixture = Fixture::new("foo[ab].txt", b"old\n", b"new\n");
    fixture.write("fooa.txt", b"neighbor\n");
    fixture.stage("fooa.txt");
    fixture.stage(&fixture.selected);
    let untouched = fixture.unselected();
    let files = fixture.worktree();
    git_engine::unstage_file(fixture.path(), &fixture.selected).unwrap();
    assert_eq!(fixture.index_content(&fixture.selected), b"old\n");
    assert_eq!(fixture.unselected(), untouched);
    assert_eq!(fixture.worktree(), files);
}

#[test]
fn legacy_reset_default_pathspec_reproduces_collateral_selection() {
    let fixture = Fixture::new("foo[ab].txt", b"old\n", b"new\n");
    fixture.write("fooa.txt", b"neighbor\n");
    fixture.stage("fooa.txt");
    fixture.stage(&fixture.selected);
    let untouched = fixture.unselected();
    let files = fixture.worktree();
    let head = fixture.repo.head().unwrap().peel_to_commit().unwrap();
    fixture.repo.reset_default(Some(head.as_object()), [fixture.selected.as_str()]).unwrap();
    assert!(
        fixture.repo.index().unwrap().get_path(Path::new("fooa.txt"), 0).is_none(),
        "legacy pathspec unexpectedly did not affect its matching neighbor"
    );
    fixture.stage("fooa.txt");
    assert_eq!(fixture.unselected(), untouched);
    assert_eq!(fixture.worktree(), files);
}

#[test]
fn selection_preserves_unselected_hunk_bytes() {
    let old: Vec<u8> = (0..30).flat_map(|line| format!("line{line}\n").into_bytes()).collect();
    let new = String::from_utf8(old.clone())
        .unwrap()
        .replace("line1\n", "first\n")
        .replace("line28\n", "last\n");
    let fixture = Fixture::new("selected.txt", &old, new.as_bytes());
    let untouched = fixture.unselected();
    let files = git_engine::diff_workdir_to_index(fixture.path()).unwrap();
    assert!(!files.is_empty());
    let selected =
        files.iter().find(|file| file.new_path.as_deref() == Some(&fixture.selected)).unwrap();
    assert!(!selected.hunks.is_empty(), "selected hunk population");
    assert_eq!(selected.hunks.len(), 2);
    let selection = selected.hunks[0].selection.as_ref().unwrap();
    git_engine::stage_hunk(fixture.path(), selection).unwrap();
    let expected = String::from_utf8(old).unwrap().replace("line1\n", "first\n");
    assert_eq!(fixture.index_content(&fixture.selected), expected.as_bytes());
    assert_eq!(
        std::fs::read(fixture.directory.path().join(&fixture.selected)).unwrap(),
        new.as_bytes()
    );
    assert_eq!(fixture.unselected(), untouched);
}
