use std::path::{Path, PathBuf};

use git2::{BranchType, Oid, Repository};

use super::{commit_all, install_pre_push_hook, scratch_repo_path, test_signature, write_file};

pub const ORIGIN: &str = "origin";
pub const MAIN_BRANCH: &str = "main";
pub const MAIN_REF: &str = "refs/heads/main";
pub const TRACKING_REF: &str = "refs/remotes/origin/main";
pub const FETCH_REFSPEC: &str = "+refs/heads/main:refs/remotes/origin/main";
pub const TRACKED_FILE: &str = "fixture.txt";
pub const INITIAL_CONTENT: &str = "initial fixture\n";
pub const LOCAL_CONTENT: &str = "local change\n";
pub const REMOTE_CONTENT: &str = "remote change\n";
pub const DIRTY_CONTENT: &str = "uncommitted change\n";
pub const LOCAL_MESSAGE: &str = "local commit";
const INITIAL_MESSAGE: &str = "initial commit";
const REMOTE_MESSAGE: &str = "remote commit";
pub const BARE_DIRECTORY: &str = "remote.git";
const CLONE_DIRECTORY: &str = "local";
const FIXTURE_COMMITTER_NAME: &str = "Fixture Committer";
const FIXTURE_COMMITTER_EMAIL: &str = "fixture-committer@example.test";

struct ScratchDirectory {
    path: PathBuf,
}

impl ScratchDirectory {
    fn new(name: &str) -> Self {
        let path = scratch_repo_path(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::create_dir(&path).unwrap();
        Self { path }
    }
}

impl Drop for ScratchDirectory {
    fn drop(&mut self) {
        let cleanup = std::fs::remove_dir_all(&self.path);
        if !std::thread::panicking() {
            cleanup.unwrap();
        }
    }
}

pub struct BareRemoteFixture {
    pub remote: Repository,
    pub local: Repository,
    root: ScratchDirectory,
}

impl BareRemoteFixture {
    pub fn new(name: &str) -> Self {
        let root = ScratchDirectory::new(name);
        let bare_path = root.path.join(BARE_DIRECTORY);
        let remote = Repository::init_bare(&bare_path).unwrap();
        test_support::commit_blob_tree(
            &remote,
            Some(MAIN_REF),
            &[],
            &[(TRACKED_FILE, INITIAL_CONTENT)],
            INITIAL_MESSAGE,
            &test_signature(),
        );
        remote.set_head(MAIN_REF).unwrap();
        let local = Repository::clone(bare_path.to_str().unwrap(), root.path.join(CLONE_DIRECTORY))
            .unwrap();
        test_support::configure_identity(&local, FIXTURE_COMMITTER_NAME, FIXTURE_COMMITTER_EMAIL);
        install_pre_push_hook(&local, "#!/bin/sh\nexit 0\n");
        {
            let tracking =
                local.find_branch(MAIN_BRANCH, BranchType::Local).unwrap().upstream().unwrap();
            assert_eq!(tracking.get().name().unwrap(), TRACKING_REF);
        }
        Self { remote, local, root }
    }

    pub fn root(&self) -> &Path {
        &self.root.path
    }

    pub fn advance_remote(&self) -> Oid {
        let parent = self.remote.find_reference(MAIN_REF).unwrap().peel_to_commit().unwrap();
        test_support::commit_child_tree(
            &self.remote,
            Some(MAIN_REF),
            parent.id(),
            &[(TRACKED_FILE, REMOTE_CONTENT)],
            REMOTE_MESSAGE,
            &test_signature(),
        )
    }

    pub fn diverge(&self) -> (Oid, Oid) {
        let parent = self.local.head().unwrap().target().unwrap();
        write_file(self.local.workdir().unwrap(), TRACKED_FILE, LOCAL_CONTENT);
        test_support::stage(&self.local, TRACKED_FILE);
        let local = commit_all(&self.local, LOCAL_MESSAGE, Some(parent));
        let remote = self.advance_remote();
        (local, remote)
    }

    pub fn dirty_worktree(&self) {
        write_file(self.local.workdir().unwrap(), TRACKED_FILE, DIRTY_CONTENT);
    }
}
