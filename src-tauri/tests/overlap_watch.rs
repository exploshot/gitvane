#[path = "../src/overlap_watch.rs"]
mod overlap_watch;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use overlap_watch::OverlapWatchEpochs;

const REPOSITORY: &str = "watch-test-repository";

#[test]
fn terminal_watch_event_supersedes_in_flight_evaluation_before_publish() {
    let epochs = Arc::new(OverlapWatchEpochs::default());
    let published = Arc::new(AtomicBool::new(false));
    let evaluating = epochs.advance(REPOSITORY).unwrap();
    let (started_send, started_recv) = std::sync::mpsc::channel();
    let (resume_send, resume_recv) = std::sync::mpsc::channel();
    let task_epochs = Arc::clone(&epochs);
    let task_published = Arc::clone(&published);
    let evaluation = std::thread::spawn(move || {
        assert!(task_epochs.is_latest(REPOSITORY, evaluating).unwrap());
        started_send.send(()).unwrap();
        resume_recv.recv().unwrap();
        task_epochs
            .publish_if_latest(REPOSITORY, evaluating, || {
                task_published.store(true, Ordering::SeqCst);
                Ok(())
            })
            .unwrap()
    });
    started_recv.recv().unwrap();
    let terminal = epochs.advance(REPOSITORY).unwrap();
    resume_send.send(()).unwrap();
    assert!(!evaluation.join().unwrap());
    assert!(!published.load(Ordering::SeqCst));
    assert!(
        epochs
            .publish_if_latest(REPOSITORY, terminal, || {
                published.store(true, Ordering::SeqCst);
                Ok(())
            })
            .unwrap()
    );
    assert!(published.load(Ordering::SeqCst));
}
