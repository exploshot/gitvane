use crate::common;

use common::{commit_all, scratch_repo_path, write_file};
use git_engine::set_ref;
use git2::Repository;
use shared_errors::Error;
use shared_types::RefSetRequest;

const FILE: &str = "tracked.txt";
const CONTENT: &str = "tracked\n";
const TARGET_REF: &str = "refs/backup/zero";
const ZERO_OID: &str = "0000000000000000000000000000000000000000";

#[test]
fn set_ref_refuses_an_all_zero_new_oid_and_writes_nothing() {
    let directory = scratch_repo_path("ref-write-zero");
    std::fs::create_dir_all(&directory).unwrap();
    let repo = Repository::init(&directory).unwrap();
    write_file(&directory, FILE, CONTENT);
    let mut index = repo.index().unwrap();
    index.add_path(std::path::Path::new(FILE)).unwrap();
    index.write().unwrap();
    commit_all(&repo, "initial", None);
    let request = RefSetRequest {
        ref_name: TARGET_REF.to_owned(),
        new_oid: ZERO_OID.to_owned(),
        expected_old_oid: None,
        allow_protected: false,
    };
    let error = set_ref(directory.to_str().unwrap(), &request).unwrap_err();
    assert!(matches!(error, Error::Validation { .. }), "{error:?}");
    assert!(repo.find_reference(TARGET_REF).is_err());
}
