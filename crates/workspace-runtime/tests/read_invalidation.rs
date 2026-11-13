use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use git2::{Repository, Signature};
use shared_types::{JobId, RepositoryStatus, WorkingTreeStatus};
use workspace_runtime::jobs::{
    GitOperationKind, GitScheduler, MutationInterruption, mutation_submission_job, named_job,
    named_job_for_request,
};
use workspace_runtime::reads::ReadOperation;

const DEADLINE: Duration = Duration::from_secs(10);
const STAGED_FILE: &str = "staged.txt";
const EXPECTED_JOBS: usize = 2;

struct Fixture {
    _root: tempfile::TempDir,
    path: PathBuf,
    repository: Repository,
}

fn fixture() -> Fixture {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("checkout");
    let repository = Repository::init(&path).unwrap();
    let signature = Signature::now("Fixture", "fixture@example.test").unwrap();
    let tree_id = repository.treebuilder(None).unwrap().write().unwrap();
    let tree = repository.find_tree(tree_id).unwrap();
    repository.commit(Some("HEAD"), &signature, &signature, "initial", &tree, &[]).unwrap();
    drop(tree);
    Fixture { _root: root, path, repository }
}

fn stage_file(fixture: &Fixture) {
    std::fs::write(fixture.path.join(STAGED_FILE), b"staged\n").unwrap();
    let mut index = fixture.repository.index().unwrap();
    index.add_path(Path::new(STAGED_FILE)).unwrap();
    index.write().unwrap();
}

fn status_job(path: &Path) -> JobId {
    named_job_for_request("get_repository_status", path, &ReadOperation::Status {}).unwrap()
}

fn staged(status: &RepositoryStatus) -> usize {
    status.entries.iter().filter(|e| matches!(e.index_status, WorkingTreeStatus::Added)).count()
}

fn spawn_status(
    scheduler: &GitScheduler,
    path: &Path,
    hold: Option<(tokio::sync::oneshot::Sender<()>, mpsc::Receiver<()>)>,
) -> tokio::task::JoinHandle<Result<RepositoryStatus, shared_errors::Error>> {
    let scheduler = scheduler.clone();
    let path = path.to_path_buf();
    let job = status_job(&path);
    tokio::spawn(async move {
        let repository = path.clone();
        scheduler
            .run_read_in_lane(
                GitOperationKind::Read,
                GitOperationKind::Read.lane(),
                Some(path),
                Some(job),
                move |_| {
                    let status = git_engine::get_repository_status(repository.to_str().unwrap())?;
                    if let Some((entered, release)) = hold {
                        entered.send(()).unwrap();
                        release.recv_timeout(DEADLINE).unwrap();
                    }
                    Ok(status)
                },
            )
            .await
    })
}

async fn wait_for_submissions(scheduler: &GitScheduler, expected: usize) {
    tokio::time::timeout(DEADLINE, async {
        while scheduler.submitted_job_count() < expected {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn a_status_read_requested_after_an_index_change_is_not_answered_by_an_older_read() {
    let fixture = fixture();
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let (entered, started) = tokio::sync::oneshot::channel();
    let (release, held) = mpsc::channel();
    let first = spawn_status(&scheduler, &fixture.path, Some((entered, held)));
    started.await.unwrap();
    stage_file(&fixture);
    scheduler.invalidate_reads();
    let second = spawn_status(&scheduler, &fixture.path, None);
    wait_for_submissions(&scheduler, EXPECTED_JOBS).await;
    release.send(()).unwrap();
    let first = first.await.unwrap().unwrap();
    let second = second.await.unwrap().unwrap();
    assert_eq!(staged(&first), 0);
    assert_eq!(staged(&second), 1);
}

#[tokio::test]
async fn a_status_read_requested_after_a_completed_mutation_is_not_answered_by_an_older_read() {
    let fixture = fixture();
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let (entered, started) = tokio::sync::oneshot::channel();
    let (release, held) = mpsc::channel();
    let first = spawn_status(&scheduler, &fixture.path, Some((entered, held)));
    started.await.unwrap();
    scheduler
        .run_mutation(
            MutationInterruption::Unsupported,
            Some(fixture.path.clone()),
            Some(mutation_submission_job(named_job("stage-file").unwrap()).unwrap()),
            |_| Ok(()),
        )
        .await
        .unwrap();
    stage_file(&fixture);
    let second = spawn_status(&scheduler, &fixture.path, None);
    wait_for_submissions(&scheduler, EXPECTED_JOBS + 1).await;
    release.send(()).unwrap();
    let first = first.await.unwrap().unwrap();
    let second = second.await.unwrap().unwrap();
    assert_eq!(staged(&first), 0);
    assert_eq!(staged(&second), 1);
}

#[tokio::test]
async fn status_reads_without_an_invalidation_between_them_share_one_execution() {
    let fixture = fixture();
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let (entered, started) = tokio::sync::oneshot::channel();
    let (release, held) = mpsc::channel();
    let first = spawn_status(&scheduler, &fixture.path, Some((entered, held)));
    started.await.unwrap();
    stage_file(&fixture);
    let second = spawn_status(&scheduler, &fixture.path, None);
    wait_for_submissions(&scheduler, EXPECTED_JOBS).await;
    release.send(()).unwrap();
    let first = first.await.unwrap().unwrap();
    let second = second.await.unwrap().unwrap();
    assert_eq!(staged(&first), 0);
    assert_eq!(staged(&second), 0);
}
