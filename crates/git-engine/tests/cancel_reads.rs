use git2::{Repository, Signature};
use shared_errors::{Error, JobCancellationCause};
use std::process::Command;

const BLOCKING_EXCLUDES_FIFO: &str = "excludes.fifo";
const TRACKED_FILE: &str = "tracked.txt";
const UNTRACKED_FILE: &str = "untracked.txt";

fn cancelled() -> Error {
    Error::JobCancelled {
        query_key: "get_worktree_states".to_owned(),
        sequence: 0,
        reason: "superseded".to_owned(),
        cause: JobCancellationCause::SupersededByNewerRequest,
    }
}

#[test]
fn superseded_worktree_state_read_kills_the_blocked_status_child_and_reports_cancellation() {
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
    std::fs::write(path.join(UNTRACKED_FILE), "content").expect("write untracked");
    let fifo = path.join(BLOCKING_EXCLUDES_FIFO);
    assert!(Command::new("mkfifo").arg(&fifo).status().expect("mkfifo").success());
    repo.config()
        .expect("config")
        .set_str("core.excludesFile", fifo.to_str().expect("utf-8 fifo"))
        .expect("excludes file");
    let repo_path = path.to_str().expect("utf-8 path").to_owned();

    let result = git_engine::get_worktree_states_with_hook(
        &repo_path,
        std::slice::from_ref(&repo_path),
        |_| Ok(()),
        &|| Err(cancelled()),
    );

    assert!(matches!(result, Err(Error::JobCancelled { .. })));
}
