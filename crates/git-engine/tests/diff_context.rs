use crate::common;

use common::{commit_all, scratch_repo_path};
use git2::Repository;
#[cfg(unix)]
use shared_types::DiffLineOrigin;
use shared_types::{DiffContext, DiffContextRequest, DiffFile, DiffTarget};
use std::path::Path;

const FILE: &str = "context.txt";
const LINE_COUNT: usize = 80;
const CHANGE_LINE: usize = 40;
#[cfg(unix)]
const NESTED: &str = "nested";
#[cfg(unix)]
const NESTED_DELTA_PATH: &str = "nested/";
#[cfg(unix)]
const ENTRY_REASON: &str = "Unchanged context is unavailable for this diff entry.";

struct Fixture {
    directory: std::path::PathBuf,
    repo: Repository,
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
        let repo = Repository::init(&directory).unwrap();
        std::fs::write(directory.join(FILE), text(false)).unwrap();
        stage(&repo, Path::new(FILE));
        commit_all(&repo, "initial", None);
        std::fs::write(directory.join(FILE), text(true)).unwrap();
        Self { directory, repo }
    }
    fn path(&self) -> &str {
        self.directory.to_str().unwrap()
    }
    fn diff_files(&self, target: &DiffTarget, expected_files: usize) -> Vec<DiffFile> {
        let files = git_engine::get_diff(self.path(), target).unwrap();
        assert!(!files.is_empty());
        assert_eq!(files.len(), expected_files);
        files
    }
    fn context(&self, target: &DiffTarget) -> DiffContext {
        let files = self.diff_files(target, 1);
        files[0].context.clone().unwrap()
    }
}

fn text(changed: bool) -> String {
    (1..=LINE_COUNT)
        .map(|line| {
            if changed && line == CHANGE_LINE {
                "changed\n".to_string()
            } else {
                format!("line {line}\n")
            }
        })
        .collect()
}

fn stage(repo: &Repository, path: &Path) {
    let mut index = repo.index().unwrap();
    index.add_path(path).unwrap();
    index.write().unwrap();
}

fn request(context: DiffContext, old_start: u32, new_start: u32, count: u32) -> DiffContextRequest {
    DiffContextRequest { context, old_start, new_start, count }
}

#[cfg(unix)]
#[test]
fn workdir_context_returns_real_prefix_suffix_and_preserves_staging_selection() {
    let fixture = Fixture::new("context-workdir");
    let files = git_engine::get_diff(fixture.path(), &DiffTarget::WorkdirToIndex).unwrap();
    assert_eq!(files.len(), 1);
    assert!(!files[0].hunks.is_empty());
    let selection = files[0].hunks[0].selection.clone().unwrap();
    let context = files[0].context.clone().unwrap();
    assert_eq!(context.old_line_count, LINE_COUNT as u32);
    assert_eq!(context.new_line_count, LINE_COUNT as u32);
    for start in [1, 61] {
        let lines = git_engine::get_diff_context(
            fixture.path(),
            &request(context.clone(), start, start, 20),
        )
        .unwrap();
        assert_eq!(lines.len(), 20);
        for (offset, line) in lines.iter().enumerate() {
            let expected = start + offset as u32;
            assert_eq!(line.origin, DiffLineOrigin::Context);
            assert_eq!(line.old_lineno, Some(expected));
            assert_eq!(line.new_lineno, Some(expected));
            assert_eq!(line.content, format!("line {expected}\n"));
            assert_eq!(line.raw_content, line.content.as_bytes());
        }
    }
    git_engine::stage_hunk(fixture.path(), &selection).unwrap();
    let mut index = fixture.repo.index().unwrap();
    index.read(true).unwrap();
    let blob = fixture.repo.find_blob(index.get_path(Path::new(FILE), 0).unwrap().id).unwrap();
    assert_eq!(blob.content(), text(true).as_bytes());
}

#[cfg(unix)]
#[test]
fn live_context_rejects_changed_workdir_and_index_snapshots() {
    let fixture = Fixture::new("context-stale");
    let workdir = fixture.context(&DiffTarget::WorkdirToIndex);
    std::fs::write(fixture.directory.join(FILE), "later\n").unwrap();
    let error =
        git_engine::get_diff_context(fixture.path(), &request(workdir, 1, 1, 1)).unwrap_err();
    assert!(error.to_string().contains("Diff source changed"));
    std::fs::write(fixture.directory.join(FILE), text(true)).unwrap();
    stage(&fixture.repo, Path::new(FILE));
    let staged = fixture.context(&DiffTarget::IndexToHead);
    std::fs::write(fixture.directory.join(FILE), "another version\n").unwrap();
    stage(&fixture.repo, Path::new(FILE));
    let error =
        git_engine::get_diff_context(fixture.path(), &request(staged, 1, 1, 1)).unwrap_err();
    assert!(error.to_string().contains("Diff source changed"));
}

#[test]
fn context_denies_absolute_parent_dot_and_git_metadata_paths() {
    let fixture = Fixture::new("context-paths");
    stage(&fixture.repo, Path::new(FILE));
    let context = fixture.context(&DiffTarget::IndexToHead);
    let paths = [
        b"../outside".as_slice(),
        b"/etc/passwd",
        b".git/config",
        b"dir/../../outside",
        b"./context.txt",
        b"dir//file",
        b"nested/",
        b"nested/inner/",
    ];
    assert!(!paths.is_empty());
    for path in paths {
        let mut forged = context.clone();
        forged.new_path_bytes = Some(path.to_vec());
        let error =
            git_engine::get_diff_context(fixture.path(), &request(forged, 1, 1, 1)).unwrap_err();
        assert!(error.to_string().contains("repository-relative path"));
    }
}

#[cfg(unix)]
#[test]
fn context_preserves_crlf_invalid_utf8_and_missing_final_newline_bytes() {
    let fixture = Fixture::new("context-exact-bytes");
    let original = b"first\r\ninvalid\xff\nold\nlast";
    std::fs::write(fixture.directory.join(FILE), original).unwrap();
    stage(&fixture.repo, Path::new(FILE));
    std::fs::write(fixture.directory.join(FILE), b"first\r\ninvalid\xff\nnew\nlast").unwrap();
    let context = fixture.context(&DiffTarget::WorkdirToIndex);
    assert_eq!(context.old_line_count, 4);
    let lines =
        git_engine::get_diff_context(fixture.path(), &request(context.clone(), 1, 1, 2)).unwrap();
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0].raw_content, b"first\r\n");
    assert_eq!(lines[1].raw_content, b"invalid\xff\n");
    let last = git_engine::get_diff_context(fixture.path(), &request(context, 4, 4, 1)).unwrap();
    assert_eq!(last.len(), 1);
    assert_eq!(last[0].raw_content, b"last");
}

#[cfg(unix)]
#[test]
fn added_and_deleted_files_have_an_explicit_empty_side() {
    let fixture = Fixture::new("context-added-deleted");
    std::fs::write(fixture.directory.join(FILE), text(false)).unwrap();
    std::fs::write(fixture.directory.join("added.txt"), "added\n").unwrap();
    let added = fixture.context(&DiffTarget::WorkdirToIndex);
    assert_eq!(added.old_line_count, 0);
    assert_eq!(added.old_path_bytes, None);
    assert_eq!(added.new_line_count, 1);
    std::fs::remove_file(fixture.directory.join("added.txt")).unwrap();
    std::fs::remove_file(fixture.directory.join(FILE)).unwrap();
    let deleted = fixture.context(&DiffTarget::WorkdirToIndex);
    assert_eq!(deleted.new_line_count, 0);
    assert_eq!(deleted.new_path_bytes, None);
    assert_eq!(deleted.old_line_count, LINE_COUNT as u32);
}

#[cfg(unix)]
#[test]
fn context_never_follows_workdir_symlinks_or_replaced_parent_directories() {
    use std::os::unix::fs::symlink;
    let fixture = Fixture::new("context-symlinks");
    let context = fixture.context(&DiffTarget::WorkdirToIndex);
    std::fs::remove_file(fixture.directory.join(FILE)).unwrap();
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join(FILE), text(true)).unwrap();
    symlink(outside.path().join(FILE), fixture.directory.join(FILE)).unwrap();
    let error =
        git_engine::get_diff_context(fixture.path(), &request(context, 1, 1, 1)).unwrap_err();
    assert!(error.to_string().contains("without symlink ancestors"));
    std::fs::remove_file(fixture.directory.join(FILE)).unwrap();
    std::fs::write(fixture.directory.join(FILE), text(false)).unwrap();
    std::fs::create_dir(fixture.directory.join("nested")).unwrap();
    let nested = Path::new("nested").join(FILE);
    std::fs::write(fixture.directory.join(&nested), text(false)).unwrap();
    stage(&fixture.repo, &nested);
    std::fs::write(fixture.directory.join(&nested), text(true)).unwrap();
    let nested_context = fixture.context(&DiffTarget::WorkdirToIndex);
    std::fs::remove_dir_all(fixture.directory.join("nested")).unwrap();
    symlink(outside.path(), fixture.directory.join("nested")).unwrap();
    let error = git_engine::get_diff_context(fixture.path(), &request(nested_context, 1, 1, 1))
        .unwrap_err();
    assert!(error.to_string().contains("without symlink ancestors"));
}

#[cfg(unix)]
#[test]
fn nested_repository_entry_is_unsupported_while_every_other_file_keeps_context() {
    let fixture = Fixture::new("context-nested-repository");
    let nested = fixture.directory.join(NESTED);
    Repository::init(&nested).unwrap();
    std::fs::write(nested.join("inner.txt"), "inner\n").unwrap();
    let files = git_engine::get_diff(fixture.path(), &DiffTarget::WorkdirToIndex).unwrap();
    assert_eq!(files.len(), 2, "workdir diff population");
    let nested_entry = files
        .iter()
        .find(|file| file.new_path.as_deref() == Some(NESTED_DELTA_PATH))
        .expect("untracked nested repository delta");
    assert!(nested_entry.context.is_none());
    assert_eq!(nested_entry.context_unavailable_reason.as_deref(), Some(ENTRY_REASON));
    let changed = files
        .iter()
        .find(|file| file.new_path.as_deref() == Some(FILE))
        .expect("modified file delta");
    assert!(changed.context_unavailable_reason.is_none());
    let context = changed.context.clone().expect("modified file context");
    assert_eq!(context.old_line_count, LINE_COUNT as u32);
    assert_eq!(context.new_line_count, LINE_COUNT as u32);
    let lines = git_engine::get_diff_context(fixture.path(), &request(context, 1, 1, 3)).unwrap();
    assert_eq!(lines.len(), 3);
    assert_eq!(lines[0].content, "line 1\n");
}
