use shared_errors::{Error, Result};
use shared_types::LeftLfsFile;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::lfs_files::{
    LfsHost, MAX_LEFT_FILES_PER_ANSWER, left_files_of, record_left_files,
};
use workspace_runtime::mutations::{MutationOperation, MutationResult};
use workspace_runtime::reads::{ReadOperation, ReadResult, ReadServices, execute_read};
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};

const LONGEST_TEXT: usize = 3 * 4096;
const TOTAL_BYTES: usize = 32 * 1024 * 1024;

struct EndlessHost {
    page: Vec<LeftLfsFile>,
    answers: AtomicUsize,
}

impl EndlessHost {
    fn naming(page: Vec<LeftLfsFile>) -> Self {
        Self { page, answers: AtomicUsize::new(0) }
    }
}

impl LfsHost for EndlessHost {
    async fn read(&self, operation: ReadOperation) -> Result<ReadResult> {
        assert!(matches!(operation, ReadOperation::LfsFilesLeft { .. }));
        self.answers.fetch_add(1, Ordering::Relaxed);
        Ok(ReadResult::LfsFilesLeft(self.page.clone()))
    }

    async fn mutate(&self, _: MutationOperation) -> Result<MutationResult> {
        panic!("a list of files changes nothing")
    }
}

fn file(path: usize, blob_oid: usize, oid: usize, reason: usize) -> LeftLfsFile {
    LeftLfsFile {
        path: "p".repeat(path),
        blob_oid: "b".repeat(blob_oid),
        oid: "a".repeat(oid),
        size: 1,
        reason: Some("r".repeat(reason)),
    }
}

#[tokio::test]
async fn a_list_from_a_host_is_bounded_in_every_text_and_in_total() {
    let longest = file(LONGEST_TEXT, 64, 64, LONGEST_TEXT);
    let host = EndlessHost::naming(vec![longest.clone()]);
    assert_eq!(left_files_of(&host, false).await.unwrap(), std::slice::from_ref(&longest));

    let refused = [
        vec![file(LONGEST_TEXT + 1, 40, 64, 1)],
        vec![file(1, 65, 64, 1)],
        vec![file(1, 40, 65, 1)],
        vec![file(1, 40, 64, LONGEST_TEXT + 1)],
        vec![file(1, 40, 64, 1); MAX_LEFT_FILES_PER_ANSWER + 1],
    ];
    let mut checked = 0;
    for page in refused {
        let host = EndlessHost::naming(page);
        let error = left_files_of(&host, false).await.unwrap_err();
        assert!(matches!(error, Error::Validation { .. }), "{error}");
        assert_eq!(host.answers.load(Ordering::Relaxed), 1);
        checked += 1;
    }
    assert_eq!(checked, 5);

    let page = vec![longest; MAX_LEFT_FILES_PER_ANSWER];
    let page_bytes = MAX_LEFT_FILES_PER_ANSWER * 2 * (LONGEST_TEXT + 64);
    let host = EndlessHost::naming(page);
    let files = left_files_of(&host, false).await.unwrap();
    let answers = TOTAL_BYTES.div_ceil(page_bytes);
    assert_eq!(host.answers.load(Ordering::Relaxed), answers);
    assert_eq!(files.len(), answers * MAX_LEFT_FILES_PER_ANSWER);
}

#[tokio::test]
async fn files_without_a_reason_are_ignored_when_only_failed_ones_were_asked() {
    let failed = file(1, 40, 64, 1);
    let waiting = LeftLfsFile { reason: None, ..failed.clone() };
    let host = EndlessHost::naming(vec![waiting.clone(), failed.clone()]);
    assert_eq!(left_files_of(&host, true).await.unwrap(), std::slice::from_ref(&failed));
    assert_eq!(left_files_of(&host, false).await.unwrap(), [waiting, failed]);
}

async fn files_left_in(scope: &Arc<RepositoryScope>, worktree: &Path) -> Vec<LeftLfsFile> {
    execute_read(
        Arc::clone(scope),
        &GitScheduler::new(Default::default()).unwrap(),
        ReadServices::default(),
        worktree.to_path_buf(),
        ReadOperation::LfsFilesLeft { only_failed: false },
        None,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .await
    .unwrap()
    .into_lfs_files_left()
    .unwrap()
}

#[tokio::test]
async fn every_worktree_keeps_the_files_left_in_it() {
    let directory = tempfile::tempdir().unwrap();
    let main = directory.path().join("main");
    let linked = directory.path().join("linked");
    let repository = git2::Repository::init(&main).unwrap();
    let signature = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
    let tree = repository.treebuilder(None).unwrap().write().unwrap();
    let tree = repository.find_tree(tree).unwrap();
    repository.commit(Some("HEAD"), &signature, &signature, "seed", &tree, &[]).unwrap();
    repository.worktree("linked", &linked, None).unwrap();
    let scope = Arc::new(RepositoryScope::default());
    for worktree in [&main, &linked] {
        let identity = repository_identity_from_directory(worktree).unwrap();
        scope.grant_repository_identity(identity, worktree, GrantSource::UserDialog).unwrap();
    }
    let (of_main, of_linked) = (file(1, 40, 64, 1), file(1, 40, 64, 2));

    record_left_files(&main, vec![of_main.clone()]).unwrap();
    record_left_files(&linked, vec![of_linked.clone()]).unwrap();

    assert_eq!(files_left_in(&scope, &main).await, [of_main]);
    assert_eq!(files_left_in(&scope, &linked).await, [of_linked]);
}
