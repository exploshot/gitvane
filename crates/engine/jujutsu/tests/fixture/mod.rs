use std::path::Path;
use std::sync::Arc;

use jj_lib::backend::{MillisSinceEpoch, Signature, Timestamp};
use jj_lib::commit::Commit;
use jj_lib::config::{ConfigLayer, ConfigSource, StackedConfig};
use jj_lib::git;
use jj_lib::gitignore::GitIgnoreFile;
use jj_lib::matchers::{EverythingMatcher, NothingMatcher};
use jj_lib::op_store::RefTarget;
use jj_lib::ref_name::{RefName, WorkspaceName};
use jj_lib::repo::{ReadonlyRepo, Repo as _};
use jj_lib::rewrite::merge_commit_trees;
use jj_lib::settings::UserSettings;
use jj_lib::working_copy::SnapshotOptions;
use jj_lib::workspace::Workspace;
use pollster::block_on;

const AUTHOR: &str = "user.name = \"Ada\"\nuser.email = \"ada@example.com\"";
const FIRST_COMMIT_MILLIS: i64 = 1_700_000_000_000;
const MINUTE_MILLIS: i64 = 60_000;
const MAX_NEW_FILE_BYTES: u64 = 1024 * 1024;

pub struct Fixture {
    directory: tempfile::TempDir,
    workspace: Workspace,
    repo: Arc<ReadonlyRepo>,
    last_commit: MillisSinceEpoch,
}

impl Fixture {
    pub fn beside_git() -> Self {
        Self::new(true)
    }

    pub fn without_visible_git() -> Self {
        Self::new(false)
    }

    fn new(visible: bool) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        let mut config = StackedConfig::with_defaults();
        config.add_layer(ConfigLayer::parse(ConfigSource::User, AUTHOR).unwrap());
        let settings = UserSettings::from_config_and_home_dir(config, None).unwrap();
        let name = WorkspaceName::DEFAULT;
        let (workspace, repo) = if visible {
            block_on(Workspace::init_colocated_git(&settings, &root, name, Default::default()))
        } else {
            block_on(Workspace::init_internal_git(&settings, &root, name, Default::default()))
        }
        .unwrap();
        Self { directory, workspace, repo, last_commit: MillisSinceEpoch(FIRST_COMMIT_MILLIS) }
    }

    fn next_committer(&mut self) -> Signature {
        self.last_commit.0 += MINUTE_MILLIS;
        Signature {
            name: "Ada".to_owned(),
            email: "ada@example.com".to_owned(),
            timestamp: Timestamp { timestamp: self.last_commit, tz_offset: 0 },
        }
    }

    pub fn root(&self) -> &Path {
        self.directory.path()
    }

    pub fn write(&self, path: &str, content: &str) {
        std::fs::write(self.root().join(path), content).unwrap();
    }

    pub fn commit(&mut self, description: &str) -> Commit {
        let committer = self.next_committer();
        block_on(async {
            let name = self.workspace.workspace_name().to_owned();
            let current = self.repo.view().get_wc_commit_id(&name).unwrap();
            let parents =
                self.repo.store().get_commit_async(current).await.unwrap().parent_ids().to_vec();
            let root = self.root().to_owned();
            let mut locked = self.workspace.start_working_copy_mutation().await.unwrap();
            let (tree, _) = locked
                .locked_wc()
                .snapshot(&SnapshotOptions {
                    base_ignores: GitIgnoreFile::empty(),
                    progress: None,
                    start_tracking_matcher: &EverythingMatcher,
                    force_tracking_matcher: &NothingMatcher,
                    max_new_file_size: MAX_NEW_FILE_BYTES,
                })
                .await
                .unwrap();
            let mut change = self.repo.start_transaction();
            let commit = change
                .repo_mut()
                .new_commit(parents, tree)
                .set_description(description)
                .set_committer(committer)
                .write()
                .await
                .unwrap();
            let working_copy = change.repo_mut().check_out(name.clone(), &commit).await.unwrap();
            change.repo_mut().rebase_descendants().await.unwrap();
            if root.join(".git").exists() {
                git::reset_head(change.repo_mut(), &name, &root, (None, &working_copy))
                    .await
                    .unwrap();
            }
            self.repo = change.commit(description).await.unwrap();
            locked.finish(self.repo.op_id().clone()).await.unwrap();
            commit
        })
    }

    pub fn commit_on(&mut self, parents: &[&Commit], tree_of: &[&Commit]) -> Commit {
        let committer = self.next_committer();
        block_on(async {
            let trees = tree_of.iter().map(|commit| (*commit).clone()).collect::<Vec<_>>();
            let tree = merge_commit_trees(self.repo.as_ref(), &trees).await.unwrap();
            let parents = parents.iter().map(|commit| commit.id().clone()).collect();
            let mut change = self.repo.start_transaction();
            let commit = change
                .repo_mut()
                .new_commit(parents, tree)
                .set_committer(committer)
                .write()
                .await
                .unwrap();
            self.repo = change.commit("put a commit on others").await.unwrap();
            commit
        })
    }

    pub fn bookmark(&mut self, name: &str, commit: &Commit) {
        let mut change = self.repo.start_transaction();
        change
            .repo_mut()
            .set_local_bookmark_target(RefName::new(name), RefTarget::normal(commit.id().clone()));
        self.repo = block_on(change.commit("set a bookmark")).unwrap();
    }
}
