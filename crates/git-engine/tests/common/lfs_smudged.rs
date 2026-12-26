use git2::Repository;
use test_support::{commit_index, write_and_stage, write_file};

use super::test_signature;

const ATTRIBUTES_FILE: &str = ".gitattributes";
const ATTRIBUTES: &str = "*.bin filter=lfs\n";
pub const CONTENT: &str = "smudged content of a large file\n";

pub fn commit_smudged(repository: &Repository, path: &str) {
    let root = repository.workdir().unwrap();
    let mut config = repository.config().unwrap();
    config.set_str("filter.lfs.clean", "git-lfs clean -- %f").unwrap();
    config.set_str("filter.lfs.required", "true").unwrap();
    repository.index().unwrap().read(true).unwrap();
    write_and_stage(repository, ATTRIBUTES_FILE, ATTRIBUTES);
    write_file(root, path, CONTENT);
    git_engine::stage_file(root.to_str().unwrap(), path).unwrap();
    repository.index().unwrap().read(true).unwrap();
    commit_index(repository, "large file", &test_signature());
    write_file(root, path, CONTENT);
}
