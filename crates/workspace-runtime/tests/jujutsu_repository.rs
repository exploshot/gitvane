#[path = "../../engine/jujutsu/tests/fixture/mod.rs"]
pub(crate) mod fixture;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use agents::{LeaseService, SystemLeaseClock};
use fixture::Fixture;
use jj_lib::config::StackedConfig;
use jj_lib::default_backend_factories::{
    default_backend_factories, default_working_copy_factories, default_working_copy_factory,
};
use jj_lib::object_id::ObjectId as _;
use jj_lib::ref_name::{RefName, RemoteName, WorkspaceName};
use jj_lib::repo::ReadonlyRepo;
use jj_lib::settings::UserSettings;
use jj_lib::workspace::{DefaultWorkspaceLoaderFactory, Workspace, WorkspaceLoaderFactory as _};
use pollster::block_on;
use shared_errors::{Error, JujutsuRefusal};
use shared_types::split_changes::{SplitCommit, SplitCommitRequest, SplitPlan};
use shared_types::{
    BranchCreateRequest, CommitRequest, DestructiveOperation, DiffTarget, HistoryEdit, Signature,
    SwitchChangesChoice, SwitchWithChangesRequest, WorkingTreeStatus,
};
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::lease_gate::LeaseMutationAdmission;
use workspace_runtime::mutations::{
    GuardedMutationSettings, MutationOperation, MutationResult, execute_guarded_mutation,
};
use workspace_runtime::reads::{ReadOperation, ReadResult, ReadServices, execute_read};
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};
use workspace_runtime::transport::{
    TransportOperation, TransportRequest, TransportResult, execute_guarded_transport,
};

const NOTE: &str = "note";
const EXTRA: &str = "extra";
const KEPT_COMMITS: &str = "refs/jj/keep/";
const PUBLISHED_BRANCH: &str = "refs/remotes/origin/develop";
const PUBLISHED_HEAD: &str = "refs/remotes/origin/HEAD";

pub(crate) struct Opened {
    path: PathBuf,
    scope: Arc<RepositoryScope>,
    scheduler: GitScheduler,
}

impl Opened {
    pub(crate) fn new(root: &Path) -> Self {
        workspace_runtime::jujutsu::keep_indexes_in(PathBuf::from(env!("CARGO_TARGET_TMPDIR")));
        let path = root.canonicalize().unwrap();
        let scope = Arc::new(RepositoryScope::default());
        let identity = repository_identity_from_directory(&path).unwrap();
        scope.grant_repository_identity(identity, &path, GrantSource::UserDialog).unwrap();
        Self { path, scope, scheduler: GitScheduler::new(Default::default()).unwrap() }
    }

    pub(crate) async fn read(&self, operation: ReadOperation) -> Result<ReadResult, Error> {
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

    pub(crate) async fn transport(
        &self,
        operation: TransportOperation,
    ) -> Result<TransportResult, Error> {
        let leases = Arc::new(LeaseService::new(1, Arc::new(SystemLeaseClock)).unwrap());
        let data = tempfile::tempdir().unwrap();
        execute_guarded_transport(
            Arc::clone(&self.scope),
            &self.scheduler,
            Arc::new(engine_git::MissingCredentialSource),
            crate::memory_key_vault::memory_vault(),
            Arc::new(LeaseMutationAdmission::new(Arc::clone(&self.scope), leases)),
            TransportRequest {
                path: self.path.clone(),
                operation,
                job: None,
                environment: engine_git::GitEnvironmentPolicy::ScrubInherited,
                data_dir: data.path().to_owned(),
            },
        )
        .await
    }

    pub(crate) async fn write(
        &self,
        operation: MutationOperation,
    ) -> Result<MutationResult, Error> {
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

    pub(crate) async fn resolve(&self, revision: &str) -> Result<String, Error> {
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

pub(crate) fn commit_request(message: &str) -> CommitRequest {
    CommitRequest {
        message: message.to_owned(),
        author: Signature {
            name: "Ada".to_owned(),
            email: "ada@example.com".to_owned(),
            timestamp: 0,
            offset_minutes: 0,
        },
        author_date: None,
        committer_date: None,
        no_verify: false,
    }
}

#[tokio::test]
async fn a_commit_git_published_meanwhile_is_followed_and_not_rewritten() {
    for published_as in ["refs/remotes/origin/topic", "refs/tags/v1"] {
        let mut fixture = Fixture::beside_git();
        fixture.write(NOTE, "one\n");
        fixture.commit("First");
        let opened = Opened::new(fixture.root());
        fixture.write(NOTE, "two\n");
        opened.write(MutationOperation::EditCommit { revision: "@".to_owned() }).await.unwrap();
        let shared = opened.resolve("@").await.unwrap();
        let git = git2::Repository::open(fixture.root()).unwrap();
        let shared = git2::Oid::from_str(&shared).unwrap();
        git.reference(published_as, shared, false, "published").unwrap();

        fixture.write(NOTE, "three\n");
        let request = commit_request("Next");
        let outcome = opened.write(MutationOperation::CreateCommit { request }).await.unwrap();
        let MutationResult::CreateCommit(written) = outcome else {
            panic!("not a commit");
        };
        let commit = git.find_commit(git2::Oid::from_str(&written.commit_oid).unwrap()).unwrap();
        assert_eq!(commit.parent_id(0).unwrap(), shared, "{published_as}");
        assert_eq!(git.refname_to_id(published_as).unwrap(), shared, "{published_as}");
    }
}

#[tokio::test]
async fn listed_blocks_become_commits_and_the_rest_stays_in_the_folder() {
    let mut fixture = Fixture::beside_git();
    fixture.write(NOTE, "one\n");
    fixture.commit("First");
    fixture.write(NOTE, "two\n");
    fixture.write(EXTRA, "extra\n");
    let opened = Opened::new(fixture.root());
    let listed = opened.read(ReadOperation::ListSplitBlocks {}).await.unwrap();
    let listed = listed.into_list_split_blocks().unwrap();
    let extra = listed.blocks.iter().find(|block| block.path == EXTRA).unwrap().number;
    let commits = vec![SplitCommit { message: "Extra".to_owned(), blocks: vec![extra] }];
    let request = SplitCommitRequest {
        plan: SplitPlan { fingerprint: listed.fingerprint, commits },
        author: commit_request("").author,
        no_verify: false,
    };
    let split = opened.write(MutationOperation::CreateSplitCommits { request }).await.unwrap();
    let split = split.into_create_split_commits().unwrap();
    assert_eq!(split.commits.len(), 1);
    assert_eq!(split.rest.len(), 1);
    assert_eq!(opened.resolve("@-").await.unwrap(), split.commits[0].commit_oid);
    let status = opened.read(ReadOperation::Status {}).await.unwrap().into_status().unwrap();
    let paths: Vec<_> = status.entries.iter().map(|entry| entry.path.as_str()).collect();
    assert_eq!(paths, [NOTE]);
}

pub(crate) fn load(root: &Path) -> (Workspace, Arc<ReadonlyRepo>) {
    let config = StackedConfig::with_defaults();
    let settings = UserSettings::from_config_and_home_dir(config, None).unwrap();
    let loader = DefaultWorkspaceLoaderFactory.create(root).unwrap();
    let workspace = loader
        .load(&settings, &default_backend_factories(), &default_working_copy_factories())
        .unwrap();
    let repo = block_on(workspace.repo_loader().load_at_head(None)).unwrap();
    (workspace, repo)
}

#[tokio::test]
async fn a_tracked_branch_is_writable_until_the_remote_names_it_as_its_main_branch() {
    let mut fixture = Fixture::beside_git();
    fixture.write(NOTE, "one\n");
    fixture.commit("First");
    fixture.write(NOTE, "two\n");
    let second = fixture.commit("Second").id().hex();
    let opened = Opened::new(fixture.root());
    let git = git2::Repository::open(fixture.root()).unwrap();
    let published = git2::Oid::from_str(&second).unwrap();
    git.reference(PUBLISHED_BRANCH, published, false, "published").unwrap();
    opened.write(MutationOperation::EditCommit { revision: "@".to_owned() }).await.unwrap();
    let (_, repo) = load(fixture.root());
    let mut change = repo.start_transaction();
    let develop = RefName::new("develop").to_remote_symbol(RemoteName::new("origin"));
    assert!(change.repo_mut().get_remote_bookmark(develop).target.is_present());
    block_on(change.repo_mut().track_remote_bookmark(develop)).unwrap();
    block_on(change.commit("track a branch")).unwrap();

    let edit = || MutationOperation::EditCommit { revision: second.clone() };
    opened.write(edit()).await.unwrap();
    git.reference_symbolic(PUBLISHED_HEAD, PUBLISHED_BRANCH, false, "published").unwrap();
    let refused = opened.write(edit()).await;
    assert!(matches!(
        refused,
        Err(Error::Jujutsu { refusal: JujutsuRefusal::Published, detail }) if detail == second
    ));
}

#[tokio::test]
async fn a_workspace_in_a_git_worktree_follows_the_head_of_that_worktree() {
    let mut fixture = Fixture::beside_git();
    fixture.write(NOTE, "one\n");
    fixture.commit("First");
    fixture.write(NOTE, "two\n");
    let request = commit_request("Second");
    let main = Opened::new(fixture.root());
    main.write(MutationOperation::CreateCommit { request }).await.unwrap();
    let git = git2::Repository::open(fixture.root()).unwrap();
    let main_head = git.head().unwrap().peel_to_commit().unwrap();

    let directory = tempfile::tempdir().unwrap();
    let place = directory.path().canonicalize().unwrap().join(EXTRA);
    git.worktree(EXTRA, &place, None).unwrap();
    let (workspace, repo) = load(fixture.root());
    block_on(Workspace::init_workspace_with_existing_repo(
        &place,
        workspace.repo_path(),
        &repo,
        default_working_copy_factory().as_ref(),
        WorkspaceName::new(EXTRA).to_owned(),
        None,
    ))
    .unwrap();
    let worktree = git2::Repository::open(&place).unwrap();
    let author = git2::Signature::now("Ada", "ada@example.com").unwrap();
    let parent = worktree.head().unwrap().peel_to_commit().unwrap();
    assert_eq!(parent.id(), main_head.id());
    let tree = parent.tree().unwrap();
    let outside =
        worktree.commit(Some("HEAD"), &author, &author, "By Git", &tree, &[&parent]).unwrap();
    std::fs::write(place.join(NOTE), "three\n").unwrap();

    let request = commit_request("Third");
    let extra = Opened::new(&place);
    let outcome = extra.write(MutationOperation::CreateCommit { request }).await.unwrap();
    let MutationResult::CreateCommit(written) = outcome else {
        panic!("not a commit");
    };
    let commit = worktree.head().unwrap().peel_to_commit().unwrap();
    assert_eq!(commit.id().to_string(), written.commit_oid);
    assert_eq!(commit.parent_id(0).unwrap(), outside);
    assert_eq!(git.refname_to_id(&format!("refs/heads/{EXTRA}")).unwrap(), outside);
    assert_eq!(git.head().unwrap().peel_to_commit().unwrap().id(), main_head.id());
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

    let status = opened.read(ReadOperation::Status {}).await.unwrap().into_status().unwrap();
    let paths = status.entries.iter().map(|entry| entry.path.as_str()).collect::<Vec<_>>();
    assert_eq!(paths, [NOTE]);
    for name in ["@-", "HEAD"] {
        assert_eq!(opened.resolve(name).await.unwrap(), outside.to_string(), "{name}");
    }
    assert!(git.find_reference(&format!("{KEPT_COMMITS}{outside}")).is_err());

    let request = commit_request("Second");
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

#[tokio::test]
async fn a_paused_git_action_is_shown_and_survives_a_refused_write() {
    for (action, mark) in [("merge", "MERGE_HEAD"), ("rebase", "rebase-merge")] {
        let mut fixture = Fixture::beside_git();
        fixture.write(NOTE, "one\n");
        fixture.commit("First");
        let opened = Opened::new(fixture.root());
        fixture.write(NOTE, "two\n");
        let request = commit_request("Second");
        opened.write(MutationOperation::CreateCommit { request }).await.unwrap();
        let git = git2::Repository::open(fixture.root()).unwrap();
        let head = git.head().unwrap().peel_to_commit().unwrap();
        let first = head.parent(0).unwrap();
        let author = git2::Signature::now("Ada", "ada@example.com").unwrap();
        let tree = first.tree().unwrap();
        let other = git.commit(None, &author, &author, "Other", &tree, &[&first]).unwrap();
        let other = git.find_annotated_commit(other).unwrap();
        if action == "merge" {
            git.merge(&[&other], None, None).unwrap();
        } else {
            let onto = git.find_annotated_commit(head.id()).unwrap();
            git.rebase(Some(&other), Some(&onto), None, None).unwrap();
        }
        assert!(git.path().join(mark).exists());

        let request = commit_request("Third");
        let refused = opened.write(MutationOperation::CreateCommit { request }).await;
        assert!(matches!(
            refused,
            Err(Error::Jujutsu { refusal: JujutsuRefusal::GitPaused, detail }) if detail == action
        ));
        assert!(git.path().join(mark).exists());
        let status = opened.read(ReadOperation::Status {}).await.unwrap().into_status().unwrap();
        assert_eq!(status.merge_state.is_some(), action == "merge");
    }
}

#[tokio::test]
async fn one_file_too_large_to_compare_leaves_the_others_readable() {
    let mut fixture = Fixture::beside_git();
    fixture.write(NOTE, "one\n");
    fixture.write("large", "small\n");
    fixture.commit("First");
    fixture.write(NOTE, "two\n");
    fixture.write("large", &"x".repeat(engine_jujutsu::MAX_FILE_BYTES + 1));
    let opened = Opened::new(fixture.root());

    let target = DiffTarget::WorkdirToIndex;
    let files = opened.read(ReadOperation::Diff { target }).await.unwrap().into_diff().unwrap();
    let [large, note] = files.as_slice() else {
        panic!("{files:?}");
    };
    assert!(large.unread_reason().is_some());
    assert_eq!((note.unread_reason(), note.hunks.len()), (None, 1));
}

#[tokio::test]
async fn a_repository_without_a_visible_git_folder_shows_its_own_branches_and_head() {
    let mut fixture = Fixture::without_visible_git();
    fixture.write(NOTE, "one\n");
    let first = fixture.commit("First");
    fixture.write(NOTE, "two\n");
    let second = fixture.commit("Second");
    fixture.bookmark("older", &first);
    fixture.bookmark("main", &second);
    fixture.write(NOTE, "three\n");
    let (first, second) = (first.id().hex(), second.id().hex());
    let inside = fixture.root().join("inside");
    std::fs::create_dir(&inside).unwrap();
    let root = fixture.root().canonicalize().unwrap();
    assert_eq!(engine_git::discover_repository_root(&inside, false).unwrap(), root);
    let opened = Opened::new(fixture.root());

    let preview = ReadOperation::FirstWindowPreview { seed_filter: None };
    let page = opened.read(preview).await.unwrap().into_first_window_preview().unwrap();
    let shown = page.nodes.iter().map(|node| node.sha.as_str()).collect::<Vec<_>>();
    assert_eq!(shown[1..], [&second, &first]);
    for (name, id) in [("refs/heads/main", &second), ("refs/heads/older", &first)] {
        assert!(
            page.refs.iter().any(|found| found.full_name == name && found.target_sha == *id),
            "{name}"
        );
    }
    for (name, id) in [("HEAD", &second), ("@-", &second), ("main", &second), ("older", &first)] {
        assert_eq!(&opened.resolve(name).await.unwrap(), id, "{name}");
    }
    for name in ["refs/heads/older", "main~1", "HEAD^"] {
        assert_eq!(opened.resolve(name).await.unwrap(), first, "{name}");
    }
    let target = DiffTarget::WorkdirToIndex;
    let files = opened.read(ReadOperation::Diff { target }).await.unwrap().into_diff().unwrap();
    let lines = files.iter().flat_map(|file| &file.hunks).flat_map(|hunk| &hunk.lines);
    let lines = lines.map(|line| line.content.as_str()).collect::<Vec<_>>();
    assert_eq!(lines, ["two\n", "three\n"]);

    let switch = |expected: &str| MutationOperation::SwitchWithChanges {
        request: SwitchWithChangesRequest {
            target: "older".to_owned(),
            choice: SwitchChangesChoice::Unspecified,
            include_untracked: false,
            expected_head_oid: Some(expected.to_owned()),
            expected_branch: Some("main".to_owned()),
        },
    };
    let stale = opened.write(switch(&first)).await;
    assert!(matches!(stale, Err(Error::SwitchMutationRefused { .. })));
    let operation = DestructiveOperation::DropCommit { commit_oid: second.clone() };
    let preview = opened.read(ReadOperation::DestructivePreview { operation }).await.unwrap();
    let preview = preview.into_preview_destructive_operation().unwrap();
    assert_eq!(preview.discarded_commits[0].sha, second);
    assert!(preview.blockers.is_empty());
    let newest = fixture.commit("Third").id().hex();
    let stale = opened.write(switch(&second)).await;
    assert!(matches!(stale, Err(Error::SwitchMutationRefused { .. })));
    opened.write(switch(&newest)).await.unwrap();
    assert_eq!(opened.resolve("HEAD").await.unwrap(), first);
    let edit = HistoryEdit::Drop { commit_oid: second };
    opened.write(MutationOperation::HistoryEdit { edit }).await.unwrap();
    assert_eq!(opened.resolve("main").await.unwrap(), first);
}

#[tokio::test]
async fn a_workspace_is_added_and_removed_with_its_git_worktree() {
    const SECOND: &str = "second";
    const KEPT: &str = "kept";
    let mut fixture = Fixture::beside_git();
    fixture.write(NOTE, "one\n");
    let first = fixture.commit("First").id().hex();
    let opened = Opened::new(fixture.root());
    let outside = tempfile::tempdir().unwrap();
    let folder = outside.path().canonicalize().unwrap().join(SECOND);
    let add = MutationOperation::AddWorktreeAtRevision {
        name: SECOND.to_owned(),
        worktree_path: folder.to_str().unwrap().to_owned(),
        start_point: first,
        placement: engine_git::WorktreePlacement::UserChosenPath,
    };
    opened.write(add).await.unwrap();
    let git = git2::Repository::open(fixture.root()).unwrap();
    assert_eq!(git.worktrees().unwrap().len(), 1);
    std::fs::write(folder.join(KEPT), "unsaved\n").unwrap();

    let remove = |path: &Path| MutationOperation::RemoveWorktree {
        confirm_without_backup: false,
        confirmed_unsaved_paths: Vec::new(),
        worktree_path: path.to_str().unwrap().to_owned(),
        force: 0,
    };
    let main = opened.write(remove(&opened.path)).await;
    assert!(matches!(main, Err(Error::Jujutsu { refusal: JujutsuRefusal::WorkspaceInUse, .. })));
    let staged = folder.join("staged");
    let second = git2::Repository::open(&folder).unwrap();
    let stage = || {
        let mut index = second.index().unwrap();
        index.add_path(Path::new("staged")).unwrap();
        index.write().unwrap();
    };
    std::fs::write(&staged, "staged\n").unwrap();
    stage();
    std::fs::write(&staged, "edited\n").unwrap();
    assert!(matches!(
        opened.write(remove(&folder)).await,
        Err(Error::Jujutsu { refusal: JujutsuRefusal::Unrecorded, detail }) if detail == "staged"
    ));
    stage();

    let secret = folder.join("secret");
    std::fs::write(folder.join(".gitignore"), "secret\n").unwrap();
    std::fs::write(&secret, "secret\n").unwrap();
    let mut index = second.index().unwrap();
    index.add_path(Path::new("secret")).unwrap();
    index.write().unwrap();
    assert!(matches!(
        opened.write(remove(&folder)).await,
        Err(Error::Jujutsu { refusal: JujutsuRefusal::Unrecorded, detail }) if detail == "secret"
    ));
    index.remove_path(Path::new("secret")).unwrap();
    index.write().unwrap();
    std::fs::remove_file(secret).unwrap();

    let aside = folder.with_file_name(format!("{SECOND}.gitvane-removing"));
    std::fs::rename(&folder, &aside).unwrap();
    opened.write(MutationOperation::PruneWorktrees { abandon_cleanup: None }).await.unwrap();
    assert!(folder.join(KEPT).exists());
    std::fs::rename(&folder, aside).unwrap();
    opened.write(remove(&folder)).await.unwrap();

    assert!(!folder.exists());
    assert!(git.worktrees().unwrap().is_empty());
    let worktrees = opened.read(ReadOperation::Worktrees {}).await.unwrap();
    assert_eq!(worktrees.into_list_worktrees().unwrap().len(), 1);
    let recorded = git
        .references_glob(&format!("{KEPT_COMMITS}*"))
        .unwrap()
        .any(|reference| reference.unwrap().peel_to_tree().unwrap().get_name(KEPT).is_some());
    assert!(recorded);
}

#[tokio::test]
async fn a_second_workspace_answers_with_its_own_head_and_branch() {
    let mut fixture = Fixture::beside_git();
    fixture.write(NOTE, "one\n");
    let first = fixture.commit("First");
    fixture.write(NOTE, "two\n");
    let second = fixture.commit("Second");
    let git = git2::Repository::open(fixture.root()).unwrap();
    git.remote("origin", "https://example.com/team/app.git").unwrap();
    let tip = git2::Oid::from_str(&second.id().hex()).unwrap();
    git.reference("refs/heads/main", tip, true, "exported").unwrap();
    git.set_head("refs/heads/main").unwrap();
    let directory = tempfile::tempdir().unwrap();
    let place = directory.path().canonicalize().unwrap().join(EXTRA);
    std::fs::create_dir(&place).unwrap();
    let (workspace, repo) = load(fixture.root());
    block_on(Workspace::init_workspace_with_existing_repo(
        &place,
        workspace.repo_path(),
        &repo,
        default_working_copy_factory().as_ref(),
        WorkspaceName::new(EXTRA).to_owned(),
        None,
    ))
    .unwrap();
    let path = place.to_str().unwrap();
    let extra = Opened::new(&place);
    let push = || ReadOperation::PublishPushTarget { remote_name: None };
    assert!(matches!(extra.read(push()).await, Err(Error::Validation { .. })));
    assert!(matches!(
        engine_git::configured_push_target(path, engine_git::GitEnvironmentPolicy::ScrubInherited),
        Err(Error::JujutsuRepository)
    ));

    let (first, second) = (first.id().hex(), second.id().hex());
    let commit_oid = first.clone();
    extra.write(MutationOperation::CheckoutCommit { commit_oid }).await.unwrap();
    let request = BranchCreateRequest { branch_name: EXTRA.to_owned(), start_point: first.clone() };
    extra.write(MutationOperation::CreateBranch { request }).await.unwrap();

    let ReadResult::PublishPushTarget(target) = extra.read(push()).await.unwrap() else {
        panic!("not a push target");
    };
    assert_eq!(target.source_branch, format!("refs/heads/{EXTRA}"));
    for name in ["HEAD", "@-"] {
        assert_eq!(extra.resolve(name).await.unwrap(), first, "{name}");
    }
    let staged = DiffTarget::TreeToIndex { old_sha: second.clone() };
    let files = extra.read(ReadOperation::Diff { target: staged }).await.unwrap();
    let lines = files.into_diff().unwrap();
    let lines = lines.iter().flat_map(|file| &file.hunks).flat_map(|hunk| &hunk.lines);
    assert_eq!(lines.map(|line| line.content.as_str()).collect::<Vec<_>>(), ["two\n", "one\n"]);
    assert_eq!(Opened::new(fixture.root()).resolve("refs/heads/main").await.unwrap(), second);
}

#[tokio::test]
async fn a_full_name_means_one_kind_of_reference() {
    let mut fixture = Fixture::without_visible_git();
    fixture.write(NOTE, "one\n");
    let first = fixture.commit("First");
    fixture.bookmark("origin/main", &first);
    let opened = Opened::new(fixture.root());
    let id = first.id().hex();
    assert_eq!(opened.resolve("refs/heads/origin/main").await.unwrap(), id);
    assert_eq!(opened.resolve("origin/main").await.unwrap(), id);
    assert!(opened.resolve("refs/remotes/origin/main").await.is_err());
}
