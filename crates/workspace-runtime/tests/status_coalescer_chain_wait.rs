use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use git_engine::STATUS_RUN_DEADLINE;
use shared_types::RepositoryStatus;
use tokio::sync::oneshot;
use workspace_runtime::status_coalescer::StatusCoalescer;

const PAST_DEADLINE: Duration = Duration::from_secs(1);
const SETTLE_STEP: Duration = Duration::from_millis(1);

fn status() -> RepositoryStatus {
    RepositoryStatus {
        head: None,
        head_sha: None,
        detached: false,
        merge_state: None,
        entries: Vec::new(),
    }
}

#[tokio::test(start_paused = true)]
async fn expired_chain_wait_follow_up_does_not_serve_later_joins() {
    let coalescer = Arc::new(StatusCoalescer::default());
    let path = std::path::PathBuf::from("repository");
    let (release, released) = oneshot::channel::<()>();
    let first = tokio::spawn({
        let coalescer = Arc::clone(&coalescer);
        let path = path.clone();
        async move {
            coalescer
                .join(path, move || async move {
                    released.await.expect("release sender alive");
                    Ok(status())
                })
                .await
        }
    });
    tokio::time::sleep(SETTLE_STEP).await;
    let follow_up = tokio::spawn({
        let coalescer = Arc::clone(&coalescer);
        let path = path.clone();
        async move { coalescer.join(path, || async { Ok(status()) }).await }
    });
    tokio::time::sleep(STATUS_RUN_DEADLINE + PAST_DEADLINE).await;
    follow_up.await.expect("follow-up joined").expect("follow-up read ok");

    let reads = Arc::new(AtomicUsize::new(0));
    let later = tokio::spawn({
        let coalescer = Arc::clone(&coalescer);
        let reads = Arc::clone(&reads);
        async move {
            coalescer
                .join(path, move || async move {
                    reads.fetch_add(1, Ordering::SeqCst);
                    Ok(status())
                })
                .await
        }
    });
    tokio::time::sleep(SETTLE_STEP).await;
    release.send(()).expect("first read waiting");
    first.await.expect("first joined").expect("first read ok");
    later.await.expect("later joined").expect("later read ok");
    assert_eq!(reads.load(Ordering::SeqCst), 1);
}
