#[path = "../../engine/jujutsu/tests/fixture/mod.rs"]
mod fixture;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use agents::{LeaseService, SystemLeaseClock};
use fixture::Fixture;
use jj_lib::object_id::ObjectId as _;
use shared_errors::{Error, JujutsuRefusal};
use shared_types::{CommitRequest, DiffTarget, Signature, WorkingTreeStatus};
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::lease_gate::LeaseMutationAdmission;
use workspace_runtime::mutations::{
    GuardedMutationSettings, MutationOperation, MutationResult, execute_guarded_mutation,
};
use workspace_runtime::reads::{ReadOperation, ReadResult, ReadServices, execute_read};
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};

const NOTE: &str = "note";

struct Opened {
    path: PathBuf,
    scope: Arc<RepositoryScope>,
    scheduler: GitScheduler,
}

impl Opened {
    fn new(root: &Path) -> Self {
        workspace_runtime::jujutsu::keep_indexes_in(PathBuf::from(env!("CARGO_TARGET_TMPDIR")));
        let path = root.canonicalize().unwrap();
        let scope = Arc::new(RepositoryScope::default());
        let identity = repository_identity_from_directory(&path).unwrap();
        scope.grant_repository_identity(identity, &path, GrantSource::UserDialog).unwrap();
        Self { path, scope, scheduler: GitScheduler::new(Default::default()).unwrap() }
    }

    async fn read(&self, operation: ReadOperation) -> Result<ReadResult, Error> {
        execute_read(
            Arc::clone(&self.scope),
            &self.scheduler,
            ReadServices::default(),
            self.path.clone(),
            operation,
            None,
            engine_git::GitEnvironmentPolicy::ScrubInherited,
        )
        .await
    }

    async fn write(&self, operation: MutationOperation) -> Result<MutationResult, Error> {
        let leases = Arc::new(LeaseService::new(1, Arc::new(SystemLeaseClock)).unwrap());
        let data = tempfile::tempdir().unwrap();
        execute_guarded_mutation(
            Arc::clone(&self.scope),
            &self.scheduler,
            self.path.clone(),
            operation,
            None,
            Arc::new(LeaseMutationAdmission::new(Arc::clone(&self.scope), leases)),
            GuardedMutationSettings {
                environment: engine_git::GitEnvironmentPolicy::ScrubInherited,
                data_dir: data.path().to_owned(),
            },
        )
        .await
    }

    async fn resolve(&self, revision: &str) -> Result<String, Error> {
        let revision = revision.to_owned();
        self.read(ReadOperation::ResolveRevision { revision }).await?.into_resolve_revision()
    }
}

#[tokio::test]
async fn history_status_and_revisions_come_from_jujutsu() {
    let mut fixture = Fixture::beside_git();
    fixture.write(NOTE, "one\n");
    let first = fixture.commit("First");
    fixture.write(NOTE, "two\n");
    let second = fixture.commit("Second");
    fixture.bookmark("older", &first);
    fixture.write(NOTE, "three\n");
    fixture.write("added", "new\n");
    let opened = Opened::new(fixture.root());

    let preview = ReadOperation::FirstWindowPreview { seed_filter: None };
    let page = opened.read(preview).await.unwrap().into_first_window_preview().unwrap();
    let [current, newer, older] = page.nodes.as_slice() else {
        panic!("{:?}", page.nodes);
    };
    assert_eq!([&newer.sha, &older.sha], [&second.id().hex(), &first.id().hex()]);
    assert_eq!(page.marks.len(), 3);
    assert_eq!(page.marks[&current.sha].working_copies, ["default"]);
    assert_eq!(page.marks[&newer.sha].change_id, second.change_id().to_string());

    assert_eq!(opened.resolve("@").await.unwrap(), current.sha);
    for name in ["@-", "HEAD", &second.change_id().to_string()] {
        assert_eq!(opened.resolve(name).await.unwrap(), newer.sha, "{name}");
    }
    assert_eq!(opened.resolve("@--").await.unwrap(), older.sha);
    assert_eq!(opened.resolve("older").await.unwrap(), older.sha);

    let status = opened.read(ReadOperation::Status {}).await.unwrap().into_status().unwrap();
    let entries = status.entries.iter().map(|entry| (entry.path.as_str(), entry.worktree_status));
    assert_eq!(
        entries.collect::<Vec<_>>(),
        [("added", WorkingTreeStatus::Added), (NOTE, WorkingTreeStatus::Modified)]
    );
    let target = DiffTarget::WorkdirToIndex;
    let files = opened.read(ReadOperation::Diff { target }).await.unwrap().into_diff().unwrap();
    let note = files.iter().find(|file| file.new_path.as_deref() == Some(NOTE)).unwrap();
    let lines = note.hunks.iter().flat_map(|hunk| &hunk.lines).map(|line| line.content.as_str());
    assert_eq!(lines.collect::<Vec<_>>(), ["two\n", "three\n"]);
}

#[tokio::test]
async fn a_conflict_inside_a_commit_is_one_changed_file() {
    let mut fixture = Fixture::beside_git();
    fixture.write(NOTE, "start\n");
    let start = fixture.commit("Start");
    fixture.write(NOTE, "right\n");
    let right = fixture.commit("Right");
    fixture.write(NOTE, "left\n");
    let left = fixture.commit("Left");
    let left = fixture.commit_on(&[&start], &[&left]);
    let merged = fixture.commit_on(&[&left, &right], &[&left, &right]);
    let opened = Opened::new(fixture.root());

    let target = DiffTarget::TreeToTree { old_sha: left.id().hex(), new_sha: merged.id().hex() };
    let listed = opened.read(ReadOperation::DiffFiles { target, tracked_only: false }).await;
    let files = listed.unwrap().into_diff_files().unwrap();
    let paths = files.iter().filter_map(|file| file.new_path.as_deref());
    assert_eq!(paths.collect::<Vec<_>>(), [NOTE]);
}

#[tokio::test]
async fn a_commit_takes_the_folder_and_what_git_did_meanwhile() {
    let mut fixture = Fixture::beside_git();
    fixture.write(NOTE, "one\n");
    fixture.commit("First");
    let opened = Opened::new(fixture.root());
    let git = git2::Repository::open(fixture.root()).unwrap();
    fixture.write("elsewhere", "git\n");
    let mut index = git.index().unwrap();
    index.add_path(Path::new("elsewhere")).unwrap();
    index.write().unwrap();
    let tree = git.find_tree(index.write_tree().unwrap()).unwrap();
    let author = git2::Signature::now("Ada", "ada@example.com").unwrap();
    let parent = git.head().unwrap().peel_to_commit().unwrap();
    let outside = git.commit(Some("HEAD"), &author, &author, "By Git", &tree, &[&parent]).unwrap();
    fixture.write(NOTE, "two\n");

    let request = CommitRequest {
        message: "Second".to_owned(),
        author: Signature {
            name: "Ada".to_owned(),
            email: "ada@example.com".to_owned(),
            timestamp: 0,
            offset_minutes: 0,
        },
        author_date: None,
        committer_date: None,
        no_verify: false,
    };
    let outcome = opened.write(MutationOperation::CreateCommit { request }).await;
    let MutationResult::CreateCommit(written) = outcome.unwrap() else {
        panic!("not a commit");
    };

    let commit = git.head().unwrap().peel_to_commit().unwrap();
    assert_eq!(commit.id().to_string(), written.commit_oid);
    assert_eq!(commit.parent_id(0).unwrap(), outside);
    assert_eq!(std::fs::read_to_string(fixture.root().join(NOTE)).unwrap(), "two\n");
    let status = opened.read(ReadOperation::Status {}).await.unwrap().into_status().unwrap();
    assert!(status.entries.is_empty(), "{:?}", status.entries);

    git.tag_lightweight("v1", commit.as_object(), false).unwrap();
    let edit = MutationOperation::EditCommit { revision: "v1".to_owned() };
    let refused = opened.write(edit).await.unwrap_err();
    assert!(matches!(refused, Error::Jujutsu { refusal: JujutsuRefusal::Published, .. }));
    assert_eq!(opened.resolve("@-").await.unwrap(), written.commit_oid);
}

#[test]
fn a_repository_without_a_visible_git_folder_starts_no_git_history() {
    let fixture = Fixture::without_visible_git();
    assert!(workspace_runtime::jujutsu::unnamed_heads(fixture.root()).is_err());
}
