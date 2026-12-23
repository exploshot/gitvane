use crate::common;

use common::scratch_repo_path;
use git_engine::get_diff;
use sha2::{Digest, Sha256};
use shared_types::{DiffFileStatus, DiffTarget};

const TRACKED: &str = "asset.bin";

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect()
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
        let pointer = format!(
            "version https://git-lfs.github.com/spec/v1\noid sha256:{oid_hex}\nsize {}\n",
            real_content.len()
        );
        test_support::commit_file_at(&repo, TRACKED, &pointer);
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
