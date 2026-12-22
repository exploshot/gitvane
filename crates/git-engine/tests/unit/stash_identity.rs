use std::path::Path;
use std::process::{Command, Output};

use git2::{Oid, Repository, Signature};
use shared_types::StashPopRequest;

use super::{LockedStash, STASH_REF};

struct Fixture {
    directory: tempfile::TempDir,
    repository: Repository,
    oids: Vec<Oid>,
}

impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let mut repository = Repository::init(directory.path()).unwrap();
        let mut config = repository.config().unwrap();
        config.set_str("user.name", "Stash identity test").unwrap();
        config.set_str("user.email", "stash@example.test").unwrap();
        let signature = Signature::now("Stash identity test", "stash@example.test").unwrap();
        std::fs::write(directory.path().join("file.txt"), "base\n").unwrap();
        {
            let mut index = repository.index().unwrap();
            index.add_path(Path::new("file.txt")).unwrap();
            index.write().unwrap();
            let tree_oid = index.write_tree().unwrap();
            let tree = repository.find_tree(tree_oid).unwrap();
            repository.commit(Some("HEAD"), &signature, &signature, "base", &tree, &[]).unwrap();
        }
        let mut oids = Vec::new();
        for body in ["first\n", "second\n", "third\n"] {
            std::fs::write(directory.path().join("file.txt"), body).unwrap();
            oids.push(repository.stash_save2(&signature, Some(body), None).unwrap());
        }
        let fixture = Self { directory, repository, oids };
        assert_eq!(fixture.identities().len(), fixture.oids.len());
        fixture
    }

    fn identities(&self) -> Vec<Oid> {
        self.repository.reflog(STASH_REF).unwrap().iter().map(|entry| entry.id_new()).collect()
    }

    fn git(&self, args: &[&str]) -> Output {
        Command::new("git")
            .arg("-c")
            .arg("core.filesRefLockTimeout=0")
            .args(args)
            .current_dir(self.directory.path())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .output()
            .unwrap()
    }
}

#[test]
fn locked_expected_identity_refuses_external_prepend_and_reflog_delete() {
    let fixture = Fixture::new();
    let before = fixture.identities();
    let selected = LockedStash::new(
        "drop_stash",
        &fixture.repository,
        1,
        &fixture.oids[1].to_string(),
        crate::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();

    let prepend = fixture.git(&["stash", "store", "-m", "external", &fixture.oids[0].to_string()]);
    assert!(!prepend.status.success(), "{}", String::from_utf8_lossy(&prepend.stderr));
    assert!(String::from_utf8_lossy(&prepend.stderr).contains("lock"));
    let delete = fixture.git(&["reflog", "delete", "--rewrite", "--updateref", "refs/stash@{0}"]);
    assert!(!delete.status.success(), "{}", String::from_utf8_lossy(&delete.stderr));
    assert!(String::from_utf8_lossy(&delete.stderr).contains("lock"));
    assert_eq!(fixture.identities(), before);

    selected.remove().unwrap();
    assert_eq!(fixture.identities(), vec![fixture.oids[2], fixture.oids[0]]);
    assert_eq!(fixture.repository.refname_to_id(STASH_REF).unwrap(), fixture.oids[2]);
    assert_eq!(
        std::fs::read_to_string(fixture.directory.path().join("file.txt")).unwrap(),
        "base\n"
    );
}

#[test]
fn released_stash_guard_allows_external_writer_and_stale_identity_is_refused() {
    let fixture = Fixture::new();
    let original = fixture.identities();
    let guard = LockedStash::new(
        "pop_stash",
        &fixture.repository,
        0,
        &fixture.oids[2].to_string(),
        crate::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    drop(guard);
    let prepend = fixture.git(&["stash", "store", "-m", "external", &fixture.oids[0].to_string()]);
    assert!(prepend.status.success(), "{}", String::from_utf8_lossy(&prepend.stderr));
    let after = fixture.identities();
    assert_eq!(after.len(), original.len() + 1);
    assert_eq!(&after[1..], original);
    assert!(matches!(
        LockedStash::new(
            "pop_stash",
            &fixture.repository,
            0,
            &fixture.oids[2].to_string(),
            crate::GitEnvironmentPolicy::ScrubInherited
        ),
        Err(shared_errors::Error::StashMutationRefused {
            reason: shared_errors::StashMutationRefusal::EntryMoved { .. },
            ..
        })
    ));
    assert_eq!(fixture.identities(), after);
}

#[test]
fn public_pop_refuses_contended_stash_lock_before_checkout() {
    let fixture = Fixture::new();
    let before = fixture.identities();
    let guard = LockedStash::new(
        "pop_stash",
        &fixture.repository,
        0,
        &fixture.oids[2].to_string(),
        crate::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    let request =
        StashPopRequest { index: 0, oid: fixture.oids[2].to_string(), reinstate_index: false };
    let error = crate::pop_stash(
        fixture.directory.path().to_str().unwrap(),
        &request,
        crate::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap_err();
    assert!(
        matches!(error, shared_errors::Error::GitContention { operation: "pop_stash", .. }),
        "{error:?}"
    );
    assert_eq!(fixture.identities(), before);
    assert_eq!(
        std::fs::read_to_string(fixture.directory.path().join("file.txt")).unwrap(),
        "base\n"
    );
    drop(guard);
    let listing = crate::pop_stash(
        fixture.directory.path().to_str().unwrap(),
        &request,
        crate::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert_eq!(listing.entries.len(), before.len() - 1);
    assert_eq!(listing.entries[0].oid, fixture.oids[1].to_string());
    assert_eq!(
        std::fs::read_to_string(fixture.directory.path().join("file.txt")).unwrap(),
        "third\n"
    );
}

#[test]
fn locked_pop_rejects_external_prepend_between_checkout_and_removal() {
    let fixture = Fixture::new();
    let before = fixture.identities();
    let selected = LockedStash::new(
        "pop_stash",
        &fixture.repository,
        0,
        &fixture.oids[2].to_string(),
        crate::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    let mut applying = Repository::open(fixture.directory.path()).unwrap();
    applying.stash_apply(0, None).unwrap();
    assert_eq!(
        std::fs::read_to_string(fixture.directory.path().join("file.txt")).unwrap(),
        "third\n"
    );

    let prepend = fixture.git(&["stash", "store", "-m", "external", &fixture.oids[0].to_string()]);
    assert!(!prepend.status.success(), "{}", String::from_utf8_lossy(&prepend.stderr));
    assert!(String::from_utf8_lossy(&prepend.stderr).contains("lock"));
    assert_eq!(fixture.identities(), before);

    selected.remove().unwrap();
    assert_eq!(fixture.identities(), vec![fixture.oids[1], fixture.oids[0]]);
    assert_eq!(fixture.repository.refname_to_id(STASH_REF).unwrap(), fixture.oids[1]);
}
