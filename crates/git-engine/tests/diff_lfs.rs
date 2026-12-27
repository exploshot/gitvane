use crate::common;

use common::scratch_repo_path;
use git_engine::{get_diff, get_diff_file_stats, read_uasset_summary};
use sha2::{Digest, Sha256};
use shared_types::{DiffFileStats, DiffFileStatus, DiffTarget, LfsBlobStatus, UassetSummaryRead};

const TRACKED: &str = "asset.bin";

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect()
}

fn pointer_text(content: &[u8]) -> String {
    format!(
        "version https://git-lfs.github.com/spec/v1\noid sha256:{}\nsize {}\n",
        sha256_hex(content),
        content.len()
    )
}

struct Fixture {
    directory: std::path::PathBuf,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}

impl Fixture {
    fn new(name: &str, real_content: &[u8]) -> Self {
        let directory = scratch_repo_path(name);
        std::fs::create_dir_all(&directory).unwrap();
        let repo = git2::Repository::init(&directory).unwrap();
        let oid_hex = sha256_hex(real_content);
        let object_path =
            repo.path().join("lfs/objects").join(&oid_hex[..2]).join(&oid_hex[2..4]).join(&oid_hex);
        std::fs::create_dir_all(object_path.parent().unwrap()).unwrap();
        std::fs::write(&object_path, real_content).unwrap();
        test_support::commit_file_at(&repo, TRACKED, &pointer_text(real_content));
        Self { directory }
    }

    fn path(&self) -> &str {
        self.directory.to_str().unwrap()
    }

    fn write_working_tree(&self, content: &[u8]) {
        std::fs::write(self.directory.join(TRACKED), content).unwrap();
    }
}

#[test]
fn working_tree_side_matching_the_real_lfs_object_is_unchanged() {
    let real_content = b"the real binary content behind the pointer".to_vec();
    let fixture = Fixture::new("diff-lfs-unchanged", &real_content);
    fixture.write_working_tree(&real_content);

    let files = get_diff(fixture.path(), &DiffTarget::WorkdirToIndex).unwrap();
    assert_eq!(files.len(), 1, "the stat-dirty LFS file must still appear in the file list");
    assert!(
        files[0].content_unchanged,
        "an unchanged LFS working file must be marked content-unchanged, not shown as changed"
    );
    assert!(files[0].hunks.is_empty());
}

#[test]
fn working_tree_side_that_really_differs_still_shows_as_modified() {
    let real_content = b"the real binary content behind the pointer".to_vec();
    let fixture = Fixture::new("diff-lfs-modified", &real_content);
    let mut edited = real_content.clone();
    edited[0] ^= 1;
    fixture.write_working_tree(&edited);

    let files = get_diff(fixture.path(), &DiffTarget::WorkdirToIndex).unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].status, DiffFileStatus::Modified);
    assert_eq!(files[0].new_path.as_deref(), Some(TRACKED));
}

#[test]
fn commit_diff_shows_no_pointer_text_and_counts_the_new_side() {
    let old_content = b"old binary content".to_vec();
    let new_content = b"new binary content that was never downloaded".to_vec();
    let fixture = Fixture::new("diff-lfs-commits", &old_content);
    let repo = git2::Repository::open(&fixture.directory).unwrap();
    let old_sha = repo.head().unwrap().target().unwrap().to_string();
    test_support::commit_file_at(&repo, TRACKED, &pointer_text(&new_content));
    let new_sha = repo.head().unwrap().target().unwrap().to_string();
    let target = DiffTarget::TreeToTree { old_sha, new_sha };

    let files = get_diff(fixture.path(), &target).unwrap();
    assert_eq!(files.len(), 1);
    assert!(files[0].binary);
    assert!(files[0].hunks.is_empty(), "the pointer text must not appear as a change");

    let stats = get_diff_file_stats(fixture.path(), &target, &[TRACKED.to_owned()]).unwrap();
    assert!(matches!(
        stats.as_slice(),
        [DiffFileStats::Lfs { status: LfsBlobStatus::NotDownloaded { size }, .. }]
            if *size == new_content.len() as u64
    ));
}

#[test]
fn working_tree_count_uses_the_size_of_the_edited_file() {
    let fixture = Fixture::new("diff-lfs-edited-size", b"short");
    let edited = b"a much longer edited file".to_vec();
    fixture.write_working_tree(&edited);

    let stats =
        get_diff_file_stats(fixture.path(), &DiffTarget::WorkdirToIndex, &[TRACKED.to_owned()])
            .unwrap();
    assert!(matches!(
        stats.as_slice(),
        [DiffFileStats::Lfs { status: LfsBlobStatus::Found { size }, .. }]
            if *size == edited.len() as u64
    ));
}

fn added_lines(files: &[shared_types::DiffFile]) -> Vec<&str> {
    let lines = files[0].hunks.iter().flat_map(|hunk| &hunk.lines);
    lines
        .filter(|line| line.origin == shared_types::DiffLineOrigin::Addition)
        .map(|line| line.content.as_str())
        .collect()
}

#[test]
fn text_that_leaves_lfs_or_is_edited_shows_its_real_lines() {
    let fixture = Fixture::new("diff-lfs-text", b"first\n");
    fixture.write_working_tree(b"first\nsecond\n");
    let files = get_diff(fixture.path(), &DiffTarget::WorkdirToIndex).unwrap();
    assert_eq!(added_lines(&files), ["second\n"]);

    let repo = git2::Repository::open(&fixture.directory).unwrap();
    let old_sha = repo.head().unwrap().target().unwrap().to_string();
    test_support::commit_file_at(&repo, TRACKED, "first\nplain\n");
    let new_sha = repo.head().unwrap().target().unwrap().to_string();
    let files = get_diff(fixture.path(), &DiffTarget::TreeToTree { old_sha, new_sha }).unwrap();
    assert_eq!(added_lines(&files), ["plain\n"]);
}

#[test]
fn a_folder_diff_leaves_out_an_only_smudged_lfs_file() {
    test_support::isolate_ambient_git_config();
    let (directory, repository) = test_support::repository();
    let root = directory.path();
    test_support::write_and_stage(&repository, "folder/edited.txt", "base\n");
    common::lfs_smudged::commit_smudged(&repository, "folder/data.bin");
    test_support::write_file(root, "folder/edited.txt", "edited\n");

    let files = git_engine::get_diff_path_whitespace_with_checkpoint(
        root.to_str().unwrap(),
        &DiffTarget::WorkdirToIndex,
        "folder/",
        false,
        &|| Ok(()),
    )
    .unwrap();

    let paths: Vec<_> = files.iter().filter_map(|file| file.new_path.as_deref()).collect();
    assert_eq!(paths, ["folder/edited.txt"]);
}

fn uasset_contents_are_read(fixture: &Fixture, path: &str, target: DiffTarget) {
    let files = get_diff(fixture.path(), &target).unwrap();
    let file = files.iter().find(|file| file.new_path.as_deref() == Some(path)).unwrap();
    let read = read_uasset_summary(fixture.path(), file.new_blob.as_ref().unwrap());
    assert!(matches!(read, Ok(UassetSummaryRead::NotAPackage)), "{path} {target:?}: {read:?}");
}

#[test]
fn an_lfs_tracked_uasset_is_read_untracked_modified_and_staged() {
    let fixture = Fixture::new("diff-lfs-uasset", b"the first content of the asset");
    let repo = git2::Repository::open(&fixture.directory).unwrap();
    std::fs::write(
        fixture.directory.join(".gitattributes"),
        "*.uasset filter=lfs diff=lfs merge=lfs -text\n",
    )
    .unwrap();
    test_support::commit_file_at(&repo, "tracked.uasset", &pointer_text(b"committed content"));
    std::fs::write(fixture.directory.join("tracked.uasset"), b"edited content").unwrap();
    std::fs::write(fixture.directory.join("new.uasset"), b"untracked content").unwrap();
    uasset_contents_are_read(&fixture, "new.uasset", DiffTarget::WorkdirToIndex);
    uasset_contents_are_read(&fixture, "tracked.uasset", DiffTarget::WorkdirToIndex);

    git_engine::stage_file(fixture.path(), "tracked.uasset").unwrap();
    uasset_contents_are_read(&fixture, "tracked.uasset", DiffTarget::IndexToHead);
}
