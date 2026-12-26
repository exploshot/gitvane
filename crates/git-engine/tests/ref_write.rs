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
    let error = set_ref(
        directory.to_str().unwrap(),
        &request,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap_err();
    assert!(matches!(error, Error::Validation { .. }), "{error:?}");
    assert!(repo.find_reference(TARGET_REF).is_err());
}

#[cfg(unix)]
#[test]
fn reference_transaction_rejection_preserves_set_and_delete() {
    use git_engine::{GitEnvironmentPolicy, delete_ref};
    use shared_types::RefDeleteRequest;

    let directory = scratch_repo_path("ref-hook-rejection");
    std::fs::create_dir_all(&directory).unwrap();
    let repo = Repository::init(&directory).unwrap();
    let oid = commit_all(&repo, "initial", None);
    repo.reference(TARGET_REF, oid, false, "seed").unwrap();
    repo.reference("refs/tags/kept", oid, false, "seed").unwrap();
    let installed = common::install_pre_push_hook(
        &repo,
        "#!/bin/sh\ncat >> hook-input\nprintf '%s\\n' \"$1\" >> hook-states\nexit 1\n",
    );
    let hook = installed.with_file_name("reference-transaction");
    std::fs::rename(&installed, &hook).unwrap();
    std::fs::rename(
        common::script_fixture::body_path(&installed),
        common::script_fixture::body_path(&hook),
    )
    .unwrap();
    let path = directory.to_str().unwrap();
    assert!(
        set_ref(
            path,
            &RefSetRequest {
                ref_name: "refs/backup/new".into(),
                new_oid: oid.to_string(),
                expected_old_oid: None,
                allow_protected: false,
            },
            git_engine::GitEnvironmentPolicy::ScrubInherited
        )
        .is_err()
    );
    assert!(repo.find_reference("refs/backup/new").is_err());
    assert!(
        delete_ref(
            path,
            &RefDeleteRequest {
                ref_name: TARGET_REF.into(),
                expected_old_oid: Some(oid.to_string()),
                allow_protected: false,
            },
            git_engine::GitEnvironmentPolicy::ScrubInherited
        )
        .is_err()
    );
    assert_eq!(repo.refname_to_id(TARGET_REF).unwrap(), oid);
    assert!(git_engine::delete_tag(path, "kept", GitEnvironmentPolicy::ScrubInherited).is_err());
    assert_eq!(repo.refname_to_id("refs/tags/kept").unwrap(), oid);
    assert_eq!(
        std::fs::read_to_string(directory.join("hook-states")).unwrap(),
        "preparing\naborted\npreparing\naborted\npreparing\naborted\n"
    );
}
