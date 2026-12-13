use git2::{Repository, Signature};
use shared_errors::{Error, JobCancellationCause};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

const SLOW_FSMONITOR_HOOK: &str = "sleep 20";
const CANCEL_AT_CHECKPOINT_CALL: usize = 3;
const CANCELLED_READ_DEADLINE: Duration = Duration::from_secs(10);
const TRACKED_FILE: &str = "tracked.txt";

#[test]
fn superseded_worktree_state_read_kills_the_status_child_and_reports_cancellation() {
    let root = tempfile::tempdir().expect("tempdir");
    let path = root.path().canonicalize().expect("canonical root");
    let repo = Repository::init(&path).expect("init");
    std::fs::write(path.join(TRACKED_FILE), "content").expect("write");
    let mut index = repo.index().expect("index");
    index.add_path(std::path::Path::new(TRACKED_FILE)).expect("add");
    index.write().expect("write index");
    let tree = repo.find_tree(index.write_tree().expect("tree")).expect("find tree");
    let signature = Signature::now("Fixture", "fixture@example.test").expect("signature");
    repo.commit(Some("HEAD"), &signature, &signature, "initial", &tree, &[]).expect("commit");
    repo.config()
        .expect("config")
        .set_str("core.fsmonitor", SLOW_FSMONITOR_HOOK)
        .expect("fsmonitor");
    let repo_path = path.to_str().expect("utf-8 path").to_owned();
    let calls = AtomicUsize::new(0);
    let checkpoint = || {
        if calls.fetch_add(1, Ordering::SeqCst) + 1 >= CANCEL_AT_CHECKPOINT_CALL {
            return Err(Error::JobCancelled {
                query_key: "get_worktree_states".to_owned(),
                sequence: 0,
                reason: "superseded".to_owned(),
                cause: JobCancellationCause::SupersededByNewerRequest,
            });
        }
        Ok(())
    };
    let started = Instant::now();

    let result = git_engine::get_worktree_states_with_hook(
        &repo_path,
        std::slice::from_ref(&repo_path),
        |_| Ok(()),
        &checkpoint,
    );

    assert!(matches!(result, Err(Error::JobCancelled { .. })));
    assert!(started.elapsed() < CANCELLED_READ_DEADLINE);
    assert!(calls.load(Ordering::SeqCst) >= CANCEL_AT_CHECKPOINT_CALL);
}
