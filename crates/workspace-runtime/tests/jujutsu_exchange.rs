use std::path::Path;

use crate::jujutsu_repository::fixture::Fixture;
use crate::jujutsu_repository::{Opened, commit_request, load};
use git2::Oid;
use jj_lib::backend::CommitId;
use jj_lib::merge::Merge;
use jj_lib::object_id::ObjectId as _;
use jj_lib::ref_name::RefName;
use pollster::block_on;
use shared_errors::{Error, JujutsuRefusal};
use shared_types::split_changes::{SplitCommit, SplitCommitRequest, SplitPlan};
use shared_types::{
    AmendedAuthor, BranchCreateRequest, BranchDeleteRequest, BranchUpstreamRequest, FetchRequest,
    HistoryEdit, PullOutcome, PullPolicy, PullRefusalReason, PullRequest, PullStatus,
    PushRefspecRequest, UndoKind, UndoRequest, UndoStep, UndoStepStatus,
};
use workspace_runtime::mutations::{MutationOperation, MutationResult};
use workspace_runtime::reads::{ReadOperation, ReadResult};
use workspace_runtime::transport::TransportOperation;

const NOTE: &str = "note";
const ORIGIN: &str = "origin";
const TOPIC: &str = "topic";
const TOPIC_REFERENCE: &str = "refs/heads/topic";
const REMOTE_HEAD: &str = "refs/remotes/origin/HEAD";
const TRACKED_MAIN: &str = "refs/remotes/origin/main";
const TRACKED_TOPIC: &str = "refs/remotes/origin/topic";

struct Exchanged {
    opened: Opened,
    git: git2::Repository,
    remote: git2::Repository,
    fixture: Fixture,
    _directory: tempfile::TempDir,
}

impl Exchanged {
    async fn new() -> Self {
        Self::over(Fixture::beside_git()).await
    }

    async fn over(mut fixture: Fixture) -> Self {
        let [trunk, _] = ["one\n", "two\n"].map(|content| {
            fixture.write(NOTE, content);
            fixture.commit(content).id().hex()
        });
        let trunk = Oid::from_str(&trunk).unwrap();
        let directory = tempfile::tempdir().unwrap();
        let remote = git2::Repository::init_bare(directory.path()).unwrap();
        let hidden = engine_shared::hidden_git_directory(fixture.root()).unwrap();
        let git = git2::Repository::open(match &hidden {
            Some(directory) => directory.as_path(),
            None => fixture.root(),
        })
        .unwrap();
        git.remote(ORIGIN, directory.path().to_str().unwrap())
            .unwrap()
            .push(&[format!("{trunk}:refs/heads/main")], None)
            .unwrap();
        remote.set_head("refs/heads/main").unwrap();
        git.reference(TRACKED_MAIN, trunk, true, ORIGIN).unwrap();
        git.reference_symbolic(REMOTE_HEAD, TRACKED_MAIN, true, ORIGIN).unwrap();
        let opened = Opened::new(fixture.root());
        let exchanged = Self { opened, git, remote, fixture, _directory: directory };
        exchanged.create("@-").await;
        exchanged
    }

    async fn create(&self, start_point: &str) {
        let request = BranchCreateRequest {
            branch_name: TOPIC.to_owned(),
            start_point: start_point.to_owned(),
        };
        self.opened.write(MutationOperation::CreateBranch { request }).await.unwrap();
    }

    async fn commit_own(&self) {
        std::fs::write(self.git.workdir().unwrap().join("own"), "own\n").unwrap();
        let request = commit_request("Own");
        self.opened.write(MutationOperation::CreateCommit { request }).await.unwrap();
        self.move_to(self.opened.resolve("@-").await.unwrap()).await;
    }

    async fn push(&self) -> Result<Oid, Error> {
        self.push_over(None).await
    }

    async fn push_over(&self, expected_remote_oid: Option<String>) -> Result<Oid, Error> {
        let request = PushRefspecRequest {
            expected_address_digest: None,
            skip_lfs_push: false,
            expected_local_oid: None,
            remote_name: ORIGIN.to_owned(),
            source_branch: TOPIC_REFERENCE.to_owned(),
            destination_branch: TOPIC_REFERENCE.to_owned(),
            expected_remote_oid,
            no_verify: false,
            lfs_allowed: Vec::new(),
        };
        let pushed = self.opened.transport(TransportOperation::PushRefspec { request }).await?;
        assert!(pushed.into_push_refspec().unwrap().warnings.is_empty());
        Ok(self.topic(&self.remote))
    }

    async fn fetch(&self) {
        let request = FetchRequest {
            remote_name: ORIGIN.to_owned(),
            refspecs: vec!["+refs/heads/*:refs/remotes/origin/*".to_owned()],
            prune: true,
            download_tags: false,
        };
        self.opened.transport(TransportOperation::Fetch { request }).await.unwrap();
    }

    async fn move_to(&self, commit: String) {
        let request = shared_types::BranchFastForwardRequest {
            branch_name: TOPIC.to_owned(),
            target: Some(commit),
            expected_tip_oid: None,
        };
        self.opened.write(MutationOperation::FastForwardBranch { request }).await.unwrap();
    }

    fn aim(&self, [own, old, other]: [Oid; 3]) {
        let (_, repo) = load(self.git.workdir().unwrap());
        let mut change = repo.start_transaction();
        let targets = [own, old, other].map(|id| CommitId::try_from_hex(id.to_string()));
        assert!(targets.iter().all(Option::is_some));
        let target = Merge::from_vec(targets.to_vec());
        change.repo_mut().set_local_bookmark_target(RefName::new(TOPIC), target);
        block_on(change.commit("move a branch")).unwrap();
    }

    fn rewrite_remote(&self) -> Oid {
        let trunk = self.remote.refname_to_id("refs/heads/main").unwrap();
        self.remote.reference(TOPIC_REFERENCE, trunk, true, ORIGIN).unwrap();
        self.someone_pushes("theirs\n")
    }

    async fn pull(&self, policy: PullPolicy) -> PullOutcome {
        let request = PullRequest { target: None, expected_branch: Some(TOPIC.to_owned()), policy };
        let pull = TransportOperation::Pull { request };
        self.opened.transport(pull).await.unwrap().into_pull_branch().unwrap()
    }

    fn topic(&self, repository: &git2::Repository) -> Oid {
        repository.refname_to_id(TOPIC_REFERENCE).unwrap()
    }

    async fn amend(&self, message: &str) -> Oid {
        let commit = self.topic(&self.git).to_string();
        self.opened.write(MutationOperation::EditCommit { revision: commit }).await.unwrap();
        let request = commit_request(message);
        let amend = MutationOperation::AmendCommit { request, author: AmendedAuthor::Kept };
        let MutationResult::AmendCommit(amended) = self.opened.write(amend).await.unwrap() else {
            panic!("not amended");
        };
        Oid::from_str(&amended.commit_oid).unwrap()
    }

    async fn step(&self, status: UndoStepStatus) -> UndoStep {
        let listing = self.opened.read(ReadOperation::ListUndoSteps {}).await.unwrap();
        let entries = listing.into_list_undo_steps().unwrap().entries;
        let found = entries.into_iter().filter(|step| step.status == status);
        found.max_by_key(|step| step.created_at_ms).unwrap()
    }

    fn someone_pushes(&self, content: &str) -> Oid {
        let parent = self.remote.find_commit(self.topic(&self.remote)).unwrap();
        let author = git2::Signature::now("Bob", "bob@example.com").unwrap();
        let blob = self.remote.blob(content.as_bytes()).unwrap();
        let mut tree = self.remote.treebuilder(None).unwrap();
        tree.insert(NOTE, blob, 0o100644).unwrap();
        let tree = self.remote.find_tree(tree.write().unwrap()).unwrap();
        self.remote
            .commit(Some(TOPIC_REFERENCE), &author, &author, content, &tree, &[&parent])
            .unwrap()
    }

    async fn undo(&self, step: &UndoStep) -> UndoStep {
        let request = undo_request(step);
        let undone = self.opened.write(MutationOperation::Undo { request }).await.unwrap();
        undone.into_undo().unwrap().step
    }

    async fn head_branch(&self) -> Option<String> {
        let ReadResult::Branches(branches) =
            self.opened.read(ReadOperation::Branches {}).await.unwrap()
        else {
            panic!("not branches");
        };
        branches.into_iter().find(|branch| branch.is_head).map(|branch| branch.name)
    }
}

fn undo_request(step: &UndoStep) -> UndoRequest {
    UndoRequest {
        entry_id: Some(step.entry_id.clone()),
        expected_entry_oid: Some(step.expected_entry_oid.clone()),
        confirm_published: false,
    }
}

fn in_jujutsu(root: &Path) -> Vec<(String, String)> {
    let index = tempfile::tempdir().unwrap();
    let repository = engine_jujutsu::JujutsuRepository::open(root, index.path()).unwrap();
    let references = repository.references(&|| Ok(())).unwrap();
    references
        .into_iter()
        .map(|found| (found.branch.full_name, found.branch.target_sha))
        .filter(|(name, _)| name.ends_with(TOPIC))
        .collect()
}

#[tokio::test]
async fn a_rewritten_branch_replaces_only_the_remote_commit_seen_last() {
    let exchanged = Exchanged::new().await;
    let first = exchanged.push().await.unwrap();
    assert_eq!(first, exchanged.topic(&exchanged.git));
    let again = exchanged.amend("Again").await;
    assert_ne!(again, first);
    assert_eq!(exchanged.push().await.unwrap(), again);
    let root = exchanged.git.workdir().unwrap();
    let both = [TOPIC_REFERENCE, TRACKED_TOPIC].map(|name| (name.to_owned(), again.to_string()));
    assert_eq!(in_jujutsu(root), both);

    exchanged.git.find_reference(REMOTE_HEAD).unwrap().delete().unwrap();
    let newest = exchanged.amend("Newest").await;
    exchanged.remote.set_head(TOPIC_REFERENCE).unwrap();
    let refused = exchanged.push().await;
    assert!(matches!(refused, Err(Error::PushNonFastForward { .. })), "{refused:?}");
    exchanged.remote.set_head("refs/heads/main").unwrap();
    assert_eq!(exchanged.push().await.unwrap(), newest);

    let theirs = exchanged.someone_pushes("theirs\n");
    exchanged.amend("Once more").await;
    let refused = exchanged.push().await;
    assert!(matches!(refused, Err(Error::PushOverwriteRefused { .. })), "{refused:?}");
    assert_eq!(exchanged.topic(&exchanged.remote), theirs);
}

#[tokio::test]
async fn a_branch_behind_the_remote_replaces_nothing_there() {
    let exchanged = Exchanged::new().await;
    let first = exchanged.push().await.unwrap();
    let theirs = exchanged.someone_pushes("theirs\n");
    exchanged.fetch().await;
    assert_eq!(exchanged.topic(&exchanged.git), theirs);
    exchanged.undo(&exchanged.step(UndoStepStatus::Applied).await).await;
    assert_eq!(exchanged.topic(&exchanged.git), first);
    let refused = exchanged.push().await;
    assert!(matches!(refused, Err(Error::PushNonFastForward { .. })), "{refused:?}");

    let request =
        BranchDeleteRequest { branch_name: TOPIC.to_owned(), force: true, expected_tip_oid: None };
    exchanged.opened.write(MutationOperation::DeleteBranch { request }).await.unwrap();
    exchanged.create("@--").await;
    let refused = exchanged.push().await;
    assert!(matches!(refused, Err(Error::PushNonFastForward { .. })), "{refused:?}");
    let request = BranchUpstreamRequest {
        branch_name: TOPIC.to_owned(),
        upstream_ref: TRACKED_TOPIC.to_owned(),
        automatic: false,
    };
    exchanged.opened.write(MutationOperation::SetBranchUpstream { request }).await.unwrap();
    assert_eq!(exchanged.topic(&exchanged.git), theirs);
    assert_eq!(exchanged.topic(&exchanged.remote), theirs);
}

#[tokio::test]
async fn a_commit_without_a_message_is_not_pushed() {
    let exchanged = Exchanged::new().await;
    let request = commit_request("Third");
    exchanged.opened.write(MutationOperation::CreateCommit { request }).await.unwrap();
    let working_copy = exchanged.opened.resolve("@").await.unwrap();
    exchanged.move_to(working_copy.clone()).await;
    assert!(matches!(
        exchanged.push().await,
        Err(Error::Jujutsu { refusal: JujutsuRefusal::CommitUndescribed, detail })
            if detail == working_copy
    ));
    assert!(exchanged.remote.find_reference(TOPIC_REFERENCE).is_err());
}

#[tokio::test]
async fn a_pull_moves_an_untouched_folder_and_a_deleted_remote_branch_hides_no_commit() {
    let exchanged = Exchanged::new().await;
    exchanged.push().await.unwrap();
    let root = exchanged.git.workdir().unwrap();
    let pull = || TransportOperation::Pull {
        request: PullRequest {
            target: None,
            expected_branch: Some(TOPIC.to_owned()),
            policy: PullPolicy::FastForwardOnly,
        },
    };
    let pulled = async || {
        exchanged.opened.transport(pull()).await.unwrap().into_pull_branch().unwrap().status
    };
    assert_eq!(exchanged.head_branch().await.as_deref(), Some(TOPIC));
    assert_eq!(pulled().await, PullStatus::UpToDate);

    let theirs = exchanged.someone_pushes("theirs\n");
    std::fs::write(root.join(NOTE), "unsaved\n").unwrap();
    assert_eq!(pulled().await, PullStatus::Refused);
    assert_eq!(std::fs::read_to_string(root.join(NOTE)).unwrap(), "unsaved\n");
    std::fs::write(root.join(NOTE), "two\n").unwrap();
    assert_eq!(pulled().await, PullStatus::FastForwarded);
    assert_eq!(std::fs::read_to_string(root.join(NOTE)).unwrap(), "theirs\n");
    assert_eq!(exchanged.opened.resolve("@-").await.unwrap(), theirs.to_string());
    let both = [TOPIC_REFERENCE, TRACKED_TOPIC].map(|name| (name.to_owned(), theirs.to_string()));
    assert_eq!(in_jujutsu(root), both);
    assert_eq!(exchanged.topic(&exchanged.git), theirs);

    exchanged.remote.find_reference(TOPIC_REFERENCE).unwrap().delete().unwrap();
    assert_eq!(pulled().await, PullStatus::UpToDate);
    assert_eq!(in_jujutsu(root), both);
    exchanged.fetch().await;
    assert!(in_jujutsu(root).is_empty());
    assert!(exchanged.git.find_reference(TOPIC_REFERENCE).is_err());
    assert_eq!(exchanged.opened.resolve("@-").await.unwrap(), theirs.to_string());
}

#[tokio::test]
async fn a_repository_without_a_visible_git_folder_pushes_and_follows_its_remote() {
    let exchanged = Exchanged::over(Fixture::without_visible_git()).await;
    exchanged.push().await.unwrap();
    let again = exchanged.amend("Again").await;
    assert_eq!(exchanged.push().await.unwrap(), again);
    assert_eq!(exchanged.head_branch().await.as_deref(), Some(TOPIC));
    let theirs = exchanged.someone_pushes("theirs\n");
    exchanged.fetch().await;
    let both = [TOPIC_REFERENCE, TRACKED_TOPIC].map(|name| (name.to_owned(), theirs.to_string()));
    assert_eq!(in_jujutsu(exchanged.fixture.root()), both);
}

#[tokio::test]
async fn undo_takes_back_an_edited_commit_and_leaves_the_remote_commit_alone() {
    let exchanged = Exchanged::new().await;
    let first = exchanged.push().await.unwrap();
    let again = exchanged.amend("Again").await;
    let tracked = || exchanged.git.refname_to_id(TRACKED_TOPIC).unwrap();
    for kind in [UndoKind::Amend, UndoKind::EditCommit] {
        let step = exchanged.step(UndoStepStatus::Applied).await;
        assert_eq!(step.kind, kind);
        assert_eq!(exchanged.undo(&step).await, step);
        assert_eq!((exchanged.topic(&exchanged.git), tracked()), (first, first));
    }
    assert_ne!(exchanged.opened.resolve("@").await.unwrap(), first.to_string());
    for branch in [first, again] {
        let request = undo_request(&exchanged.step(UndoStepStatus::Undone).await);
        exchanged.opened.write(MutationOperation::Redo { request }).await.unwrap();
        assert_eq!((exchanged.topic(&exchanged.git), tracked()), (branch, first));
    }
    assert_eq!(exchanged.opened.resolve("@").await.unwrap(), again.to_string());
}

#[tokio::test]
async fn a_pull_with_rebase_puts_the_own_commits_on_the_new_remote_commit() {
    let exchanged = Exchanged::new().await;
    exchanged.push().await.unwrap();
    let root = exchanged.git.workdir().unwrap();
    std::fs::write(root.join("own"), "own\n").unwrap();
    let request = commit_request("Own");
    exchanged.opened.write(MutationOperation::CreateCommit { request }).await.unwrap();
    let theirs = exchanged.someone_pushes("theirs\n");

    let pulled = exchanged.pull(PullPolicy::Rebase).await;
    assert_eq!(pulled.status, PullStatus::Rebased);
    assert_eq!(pulled.head_oid, Some(exchanged.opened.resolve("@-").await.unwrap()));
    assert_eq!(exchanged.opened.resolve("@--").await.unwrap(), theirs.to_string());
    assert_eq!(std::fs::read_to_string(root.join(NOTE)).unwrap(), "theirs\n");
    assert_eq!(std::fs::read_to_string(root.join("own")).unwrap(), "own\n");
}

#[tokio::test]
async fn a_branch_moved_on_both_sides_is_rebased_by_the_next_pull() {
    let exchanged = Exchanged::new().await;
    exchanged.push().await.unwrap();
    let root = exchanged.git.workdir().unwrap();
    exchanged.commit_own().await;
    let theirs = exchanged.someone_pushes("theirs\n").to_string();

    let refused = exchanged.pull(PullPolicy::FastForwardOnly).await;
    assert_eq!(refused.refusal_reason, Some(PullRefusalReason::Diverged));
    let pulled = exchanged.pull(PullPolicy::Rebase).await;
    assert_eq!(pulled.status, PullStatus::Rebased);
    let own = exchanged.opened.resolve("@-").await.unwrap();
    assert_eq!(exchanged.opened.resolve("@--").await.unwrap(), theirs);
    let both = [(TOPIC_REFERENCE, own), (TRACKED_TOPIC, theirs)];
    assert_eq!(in_jujutsu(root), both.map(|(name, target)| (name.to_owned(), target)));
}

#[tokio::test]
async fn a_pull_over_a_rewritten_remote_brings_back_nothing_that_was_removed_there() {
    for own_commit in [true, false] {
        let exchanged = Exchanged::new().await;
        exchanged.push().await.unwrap();
        let root = exchanged.git.workdir().unwrap();
        if own_commit {
            exchanged.commit_own().await;
        }
        let theirs = exchanged.rewrite_remote().to_string();

        let pulled = exchanged.pull(PullPolicy::Rebase).await;
        assert_eq!(pulled.status, PullStatus::Rebased);
        let (head, parent) = if own_commit { ("@-", "@--") } else { ("@-", "@-") };
        assert_eq!(exchanged.opened.resolve(parent).await.unwrap(), theirs);
        let head = exchanged.opened.resolve(head).await.unwrap();
        let both = [(TOPIC_REFERENCE, head.clone()), (TRACKED_TOPIC, theirs)];
        assert_eq!(in_jujutsu(root), both.map(|(name, target)| (name.to_owned(), target)));
        assert_eq!(exchanged.push().await.unwrap().to_string(), head);
        assert_eq!(std::fs::read_to_string(root.join(NOTE)).unwrap(), "theirs\n");
    }
}

#[tokio::test]
async fn a_pull_after_a_fetch_leaves_no_own_commit_behind() {
    let exchanged = Exchanged::new().await;
    let pushed = exchanged.push().await.unwrap();
    exchanged.commit_own().await;
    let own = exchanged.topic(&exchanged.git);
    let theirs = exchanged.someone_pushes("theirs\n");
    exchanged.fetch().await;
    exchanged.aim([theirs, pushed, own]);

    let pulled = exchanged.pull(PullPolicy::Rebase).await;
    assert_eq!(pulled.status, PullStatus::Rebased);
    assert_eq!(exchanged.opened.resolve("@--").await.unwrap(), theirs.to_string());
    let own = exchanged.opened.resolve("@-").await.unwrap();
    let root = exchanged.git.workdir().unwrap();
    assert_eq!(in_jujutsu(root)[0], (TOPIC_REFERENCE.to_owned(), own));
    assert_eq!(std::fs::read_to_string(root.join("own")).unwrap(), "own\n");
}

#[tokio::test]
async fn a_pull_without_own_commits_puts_the_branch_on_the_remote_commit() {
    let exchanged = Exchanged::new().await;
    let first = exchanged.topic(&exchanged.git);
    exchanged.commit_own().await;
    let pushed = exchanged.push().await.unwrap();
    let theirs = exchanged.rewrite_remote();
    exchanged.fetch().await;
    exchanged.aim([first, pushed, theirs]);

    let pulled = exchanged.pull(PullPolicy::Rebase).await;
    assert_eq!(pulled.status, PullStatus::Rebased);
    let root = exchanged.git.workdir().unwrap();
    let both = [TOPIC_REFERENCE, TRACKED_TOPIC].map(|name| (name.to_owned(), theirs.to_string()));
    assert_eq!(in_jujutsu(root), both);
    assert_eq!(exchanged.opened.resolve("@-").await.unwrap(), theirs.to_string());
}

#[tokio::test]
async fn a_pull_after_a_rewrite_changes_nothing_and_is_refused_once_the_remote_moved() {
    let exchanged = Exchanged::new().await;
    exchanged.push().await.unwrap();
    let root = exchanged.git.workdir().unwrap();
    let own = exchanged.amend("Again").await.to_string();
    let folder = exchanged.opened.resolve("@").await.unwrap();
    let references = in_jujutsu(root);

    let pulled = exchanged.pull(PullPolicy::Rebase).await;
    assert_eq!((pulled.status, pulled.head_oid), (PullStatus::UpToDate, Some(own.clone())));
    assert_eq!(in_jujutsu(root), references);
    assert_eq!(exchanged.opened.resolve("@").await.unwrap(), folder);

    exchanged.someone_pushes("theirs\n");
    let refused = exchanged.pull(PullPolicy::Rebase).await;
    assert_eq!(refused.refusal_reason, Some(PullRefusalReason::Diverged));
    assert_eq!(exchanged.topic(&exchanged.git).to_string(), own);
    assert_eq!(exchanged.opened.resolve("@").await.unwrap(), folder);
}

#[tokio::test]
async fn a_split_of_a_pushed_commit_keeps_everything_on_the_branch() {
    for split in [1, 2] {
        let exchanged = Exchanged::new().await;
        let root = exchanged.git.workdir().unwrap();
        std::fs::write(root.join("other"), "other\n").unwrap();
        exchanged.commit_own().await;
        let revision = exchanged.opened.resolve("@-").await.unwrap();
        exchanged.opened.write(MutationOperation::EditCommit { revision }).await.unwrap();
        let pushed = exchanged.push().await.unwrap();
        let tree = |commit: Oid| exchanged.remote.find_commit(commit).unwrap().tree_id();

        let listed = exchanged.opened.read(ReadOperation::ListSplitBlocks {}).await.unwrap();
        let listed = listed.into_list_split_blocks().unwrap();
        assert_eq!(listed.blocks.len(), 2);
        let commits = listed.blocks.iter().take(split).map(|block| SplitCommit {
            message: format!("With {}", block.path),
            blocks: vec![block.number],
        });
        let request = SplitCommitRequest {
            plan: SplitPlan { fingerprint: listed.fingerprint.clone(), commits: commits.collect() },
            author: commit_request("").author,
            no_verify: false,
        };
        exchanged.opened.write(MutationOperation::CreateSplitCommits { request }).await.unwrap();
        assert_eq!(exchanged.push().await.unwrap(), exchanged.topic(&exchanged.git));
        assert_ne!(exchanged.topic(&exchanged.remote), pushed);
        assert_eq!(tree(exchanged.topic(&exchanged.remote)), tree(pushed));
    }
}

#[tokio::test]
async fn a_dropped_commit_leaves_the_remote_only_when_asked_and_one_undo_brings_it_back() {
    let exchanged = Exchanged::new().await;
    let root = exchanged.git.workdir().unwrap();
    let dropped = exchanged.topic(&exchanged.git).to_string();
    exchanged.commit_own().await;
    let first = exchanged.push().await.unwrap();

    let drop = || MutationOperation::HistoryEdit {
        edit: HistoryEdit::Drop { commit_oid: dropped.clone() },
    };
    exchanged.opened.write(drop()).await.unwrap();
    let rewritten = exchanged.topic(&exchanged.git);
    assert_ne!(rewritten, first);
    let again = exchanged.opened.write(drop()).await;
    assert!(matches!(again, Err(Error::HistoryEditRefused { .. })), "{again:?}");
    let refused = exchanged.push().await;
    assert!(matches!(refused, Err(Error::PushNonFastForward { .. })), "{refused:?}");
    assert_eq!(exchanged.push_over(Some(first.to_string())).await.unwrap(), rewritten);
    assert_eq!(std::fs::read_to_string(root.join(NOTE)).unwrap(), "one\n");

    exchanged.undo(&exchanged.step(UndoStepStatus::Applied).await).await;
    assert_eq!(exchanged.topic(&exchanged.git), first);
    assert_eq!(exchanged.opened.resolve("@-").await.unwrap(), first.to_string());
    assert_eq!(exchanged.git.refname_to_id(TRACKED_TOPIC).unwrap(), rewritten);
    assert_eq!(exchanged.topic(&exchanged.remote), rewritten);
    assert_eq!(std::fs::read_to_string(root.join(NOTE)).unwrap(), "two\n");
    assert_eq!(std::fs::read_to_string(root.join("own")).unwrap(), "own\n");
}
