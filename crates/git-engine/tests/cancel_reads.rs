use git2::{Repository, Signature};
use shared_errors::{Error, JobCancellationCause};
use std::ffi::CString;
use std::fs::OpenOptions;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::OpenOptionsExt;
use std::sync::mpsc;
use std::time::Duration;

const BLOCKING_EXCLUDES_FIFO: &str = "excludes.fifo";
const TRACKED_FILE: &str = "tracked.txt";
const FIFO_PERMISSIONS: libc::mode_t = 0o600;
const CANCEL_DEADLINE: Duration = Duration::from_secs(10);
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
    let fifo_c = CString::new(fifo.as_os_str().as_bytes()).expect("fifo path");
    assert_eq!(unsafe { libc::mkfifo(fifo_c.as_ptr(), FIFO_PERMISSIONS) }, 0);
    repo.config()
        .expect("config")
        .set_str("core.excludesFile", fifo.to_str().expect("utf-8 fifo"))
        .expect("excludes file");
    let repo_path = path.to_str().expect("utf-8 path").to_owned();

    let (result_tx, result_rx) = mpsc::channel();
    let reader = std::thread::spawn(move || {
        result_tx
            .send(git_engine::get_worktree_states_with_hook(
                &repo_path,
                std::slice::from_ref(&repo_path),
                |_| Ok(()),
                &git_engine::get_repository_status_with_checkpoint,
                &|| Err(cancelled()),
            ))
            .expect("reader result");
    });

    let outcome = result_rx.recv_timeout(CANCEL_DEADLINE);
    if outcome.is_err() {
        OpenOptions::new()
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&fifo)
            .expect("release blocked git");
    }
    reader.join().expect("reader thread");
    let result = outcome.expect("superseded read must be cancelled before the deadline");
    assert!(matches!(result, Err(Error::JobCancelled { .. })));
}
