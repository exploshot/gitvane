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
        "prepared\naborted\nprepared\naborted\nprepared\naborted\n"
    );
}

#[cfg(unix)]
#[test]
fn reference_transaction_reports_git_input_and_ignores_post_commit_exit() {
    let directory = scratch_repo_path("ref-hook-input");
    std::fs::create_dir_all(&directory).unwrap();
    let repo = Repository::init(&directory).unwrap();
    let oid = commit_all(&repo, "initial", None);
    let hooks = directory.join("relative-hooks");
    std::fs::create_dir(&hooks).unwrap();
    common::script_fixture::write_executable(
        &hooks.join("reference-transaction"),
        "#!/bin/sh\ncat >> hook-input\nprintf '%s\\n' \"$1\" >> hook-states\n[ \"$1\" = prepared ]\n",
    );
    repo.config().unwrap().set_str("core.hooksPath", "relative-hooks").unwrap();
    let request = RefSetRequest {
        ref_name: TARGET_REF.into(),
        new_oid: oid.to_string(),
        expected_old_oid: None,
        allow_protected: false,
    };
    set_ref(
        directory.to_str().unwrap(),
        &request,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert_eq!(repo.refname_to_id(TARGET_REF).unwrap(), oid);
    assert_eq!(
        std::fs::read_to_string(directory.join("hook-input")).unwrap(),
        format!("{ZERO_OID} {oid} {TARGET_REF}\n{ZERO_OID} {oid} {TARGET_REF}\n")
    );
    assert_eq!(
        std::fs::read_to_string(directory.join("hook-states")).unwrap(),
        "prepared\ncommitted\n"
    );
    std::fs::remove_file(hooks.join("reference-transaction")).unwrap();
    std::fs::write(hooks.join("reference-transaction"), "exit 1").unwrap();
    set_ref(
        directory.to_str().unwrap(),
        &request,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    std::fs::remove_file(hooks.join("reference-transaction")).unwrap();
    set_ref(
        directory.to_str().unwrap(),
        &request,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    common::script_fixture::write_executable(
        &hooks.join("reference-transaction"),
        "#!/bin/sh\ncat > /dev/null\nif [ \"$1\" = committed ]; then echo committed-refused >&2; exit 1; fi\n",
    );
    let committed = set_ref(
        directory.to_str().unwrap(),
        &request,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert!(
        matches!(committed.warnings.as_slice(), [shared_types::RefTransactionWarning::CommittedHook { detail }] if detail.contains("committed-refused"))
    );
    std::fs::remove_file(hooks.join("reference-transaction")).unwrap();
    for prepared_success in [true, false] {
        let hook = hooks.join("reference-transaction");
        common::script_fixture::write_executable(
            &hook,
            &format!(
                "#!/bin/sh\ncat > /dev/null\nrm relative-hooks/reference-transaction\nprintf '#!/gitvane-missing-interpreter\\n' > relative-hooks/reference-transaction\nchmod +x relative-hooks/reference-transaction\nexit {}\n",
                if prepared_success { 0 } else { 1 }
            ),
        );
        let result = set_ref(
            directory.to_str().unwrap(),
            &request,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        );
        if prepared_success {
            let outcome = result.expect("committed refs return success");
            assert!(
                matches!(outcome.warnings.as_slice(), [shared_types::RefTransactionWarning::CommittedHook { detail }]
                if detail.contains("reference-transaction"))
            );
        } else {
            assert!(matches!(result.unwrap_err(), Error::WorktreeRollbackFailed { original, .. }
                if matches!(*original, Error::ReferenceTransactionHookRejected { .. })));
        }
        assert_eq!(repo.refname_to_id(TARGET_REF).unwrap(), oid);
        assert!(!repo.path().join(format!("{TARGET_REF}.lock")).exists());
        std::fs::remove_file(hook).unwrap();
    }
}

#[cfg(unix)]
#[test]
fn reference_transaction_uses_linked_worktree_hooks_path_and_environment() {
    const ISOLATED: &str = "GITVANE_REF_HOOK_ENVIRONMENT_TEST";
    if std::env::var_os(ISOLATED).is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "ref_write::reference_transaction_uses_linked_worktree_hooks_path_and_environment",
                "--nocapture",
            ])
            .env(ISOLATED, "1")
            .env("GIT_INDEX_FILE", "inherited-index")
            .env("GIT_OBJECT_DIRECTORY", "inherited-objects")
            .env("GIT_NAMESPACE", "inherited-namespace")
            .env("GIT_CONFIG_COUNT", "1")
            .env("GIT_CONFIG_KEY_0", "core.hooksPath")
            .env("GIT_CONFIG_VALUE_0", "caller-hooks")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
        return;
    }
    let directory = scratch_repo_path("ref-hook-worktree");
    std::fs::create_dir_all(&directory).unwrap();
    let repo = Repository::init(&directory).unwrap();
    let oid = commit_all(&repo, "initial", None);
    let branch = repo.branch("linked", &repo.find_commit(oid).unwrap(), false).unwrap();
    let linked_path = directory.join("linked");
    let mut options = git2::WorktreeAddOptions::new();
    options.reference(Some(branch.get()));
    repo.worktree("linked", &linked_path, Some(&options)).unwrap();
    let linked = Repository::open(&linked_path).unwrap();
    let hooks = linked_path.join("local-hooks");
    std::fs::create_dir(&hooks).unwrap();
    common::script_fixture::write_executable(
        &hooks.join("reference-transaction"),
        "#!/bin/sh\ncat > hook-input\nprintf '%s' \"$GIT_DIR\" > hook-git-dir\nprintf '%s' \"$GIT_INDEX_FILE$GIT_OBJECT_DIRECTORY$GIT_NAMESPACE$GIT_CONFIG_COUNT\" > hook-environment\nexit 1\n",
    );
    repo.config().unwrap().set_str("core.hooksPath", "local-hooks").unwrap();
    assert!(
        set_ref(
            linked_path.to_str().unwrap(),
            &RefSetRequest {
                ref_name: TARGET_REF.into(),
                new_oid: oid.to_string(),
                expected_old_oid: None,
                allow_protected: false,
            },
            git_engine::GitEnvironmentPolicy::ScrubInherited
        )
        .is_err()
    );
    assert!(repo.find_reference(TARGET_REF).is_err());
    assert_eq!(
        std::fs::read_to_string(linked_path.join("hook-input")).unwrap(),
        format!("{ZERO_OID} {oid} {TARGET_REF}\n")
    );
    assert_eq!(
        std::fs::read_to_string(linked_path.join("hook-git-dir")).unwrap(),
        linked.path().to_str().unwrap()
    );
    assert_eq!(std::fs::read_to_string(linked_path.join("hook-environment")).unwrap(), "");
    let caller_hooks = linked_path.join("caller-hooks");
    std::fs::create_dir(&caller_hooks).unwrap();
    common::script_fixture::write_executable(
        &caller_hooks.join("reference-transaction"),
        "#!/bin/sh\ncat > /dev/null\nprintf '%s' \"$GIT_INDEX_FILE$GIT_OBJECT_DIRECTORY$GIT_NAMESPACE:$GIT_CONFIG_COUNT\" > caller-environment\nexit 1\n",
    );
    assert!(matches!(
        set_ref(
            linked_path.to_str().unwrap(),
            &RefSetRequest {
                ref_name: TARGET_REF.to_owned(),
                new_oid: oid.to_string(),
                expected_old_oid: None,
                allow_protected: false,
            },
            git_engine::GitEnvironmentPolicy::HonourCaller
        ),
        Err(Error::ReferenceTransactionHookRejected { .. })
    ));
    repo.branch("caller-kept", &repo.find_commit(oid).unwrap(), false).unwrap();
    assert!(matches!(
        git_engine::delete_branch(
            linked_path.to_str().unwrap(),
            &shared_types::BranchDeleteRequest {
                branch_name: "caller-kept".to_owned(),
                force: true,
                expected_tip_oid: Some(oid.to_string()),
            },
            git_engine::GitEnvironmentPolicy::HonourCaller
        ),
        Err(Error::ReferenceTransactionHookRejected { .. })
    ));
    assert_eq!(repo.refname_to_id("refs/heads/caller-kept").unwrap(), oid);
    repo.reference("refs/tags/caller-kept", oid, false, "seed").unwrap();
    assert!(matches!(
        git_engine::delete_tag(
            linked_path.to_str().unwrap(),
            "caller-kept",
            git_engine::GitEnvironmentPolicy::HonourCaller
        ),
        Err(Error::ReferenceTransactionHookRejected { .. })
    ));
    assert_eq!(repo.refname_to_id("refs/tags/caller-kept").unwrap(), oid);
    let main_hooks = directory.join("caller-hooks");
    std::fs::create_dir(&main_hooks).unwrap();
    common::script_fixture::write_executable(
        &main_hooks.join("reference-transaction"),
        "#!/bin/sh\ncat >> hook-input\nexit 1\n",
    );
    assert!(matches!(
        git_engine::create_local_check_worktree(
            directory.to_str().unwrap(),
            &oid.to_string(),
            git_engine::GitEnvironmentPolicy::HonourCaller
        ),
        Err(Error::ReferenceTransactionHookRejected { .. })
    ));
    let input = std::fs::read_to_string(directory.join("hook-input")).unwrap();
    let lines = input.lines().collect::<Vec<_>>();
    assert_eq!(lines.len(), 2, "refused creation has no deletion to notify");
    assert_eq!(lines[0], lines[1]);
    assert!(lines[0].starts_with(&format!("{ZERO_OID} {oid} refs/heads/gitvane/local-checks/")));
    let restore_ref = "refs/ngg/stack-restore/caller/kept";
    repo.reference(restore_ref, oid, false, "seed").unwrap();
    assert!(matches!(
        git_engine::delete_restore_points(
            directory.to_str().unwrap(),
            &std::collections::BTreeSet::from(["caller".to_owned()]),
            git_engine::GitEnvironmentPolicy::HonourCaller
        ),
        Err(Error::ReferenceTransactionHookRejected { .. })
    ));
    assert_eq!(repo.refname_to_id(restore_ref).unwrap(), oid);
    assert_eq!(std::fs::read_to_string(linked_path.join("caller-environment")).unwrap(), ":1");
}
