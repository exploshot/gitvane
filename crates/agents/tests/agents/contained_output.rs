use super::*;
use agents::MAX_WORKER_OUTPUT_UPDATES;
use agents::microvm::task_protocol::MIN_GUEST_OUTPUT_UPDATES;
use shared_types::microvm::EventBytes;
use shared_types::remote_workers::{
    MAX_WORKER_OUTPUT_CHUNK_BYTES, WorkerOutputUpdate, WorkerStream,
};

const UTF8_SCALARS: [&str; 3] = ["¢", "€", "🦀"];
const FOUR_BYTE_SCALAR: &str = "🦀";
const REPLACEMENT: &str = "\u{fffd}";
const STREAM_COUNT: usize = 2;
const CONTROL_UPDATES: usize = 2;
const TEST_DROPPED: u64 = 7;

fn event(sequence: u64, stream: WorkerStream, bytes: Vec<u8>) -> SessionEvent {
    let bytes = EventBytes::try_from(bytes).expect("bounded frame");
    match stream {
        WorkerStream::Stdout => SessionEvent::Stdout { sequence, bytes },
        WorkerStream::Stderr => SessionEvent::Stderr { sequence, bytes },
    }
}

async fn collect(
    frames: Vec<(WorkerStream, Vec<u8>)>,
    capacity: usize,
    truncated: bool,
) -> Vec<WorkerOutputUpdate> {
    assert!(!frames.is_empty());
    let fixture = Fixture::new(None);
    let (service, worktree) = contained_service(&fixture);
    let (sender, events) = mpsc::channel(frames.len() + CONTROL_UPDATES);
    let mut sequence = FIRST_EVENT_SEQUENCE;
    for (stream, bytes) in frames {
        assert!(!bytes.is_empty());
        assert!(bytes.len() <= MAX_WORKER_OUTPUT_CHUNK_BYTES);
        sender.send(event(sequence, stream, bytes)).await.expect("output event");
        sequence += 1;
    }
    if truncated {
        sender
            .send(SessionEvent::OutputTruncated { sequence, dropped_bytes: TEST_DROPPED })
            .await
            .expect("truncation event");
        sequence += 1;
    }
    sender
        .send(SessionEvent::Exited {
            sequence,
            outcome: GuestExit::Code { code: SUCCESS_EXIT_CODE },
        })
        .await
        .expect("exit event");
    let (backend, _, _, _) = contained_backend(true, events, clean_contained_report(), None, false);
    let (worker, mut output) = start_owned_contained_worker(
        service,
        worktree,
        CONTAINED_OWNER,
        CONTAINED_TASK,
        contained_timing(),
        contained_task_with_output_updates(CONTAINED_RUNTIME, CONTAINED_WAIT, capacity),
        backend,
    )
    .expect("worker");
    let completion =
        tokio::time::timeout(CONTAINED_WAIT, worker.wait()).await.expect("completion deadline");
    assert!(completion.teardown_confirmed);
    assert_eq!(
        completion.outcome.expect("successful completion"),
        WorkerOutcome::Exited { code: SUCCESS_EXIT_CODE as u8 }
    );
    let mut updates = Vec::new();
    while let Ok(update) = output.try_recv() {
        updates.push(update);
    }
    assert!(updates.len() >= CONTROL_UPDATES);
    assert!(updates.len() <= capacity);
    assert!(matches!(updates.last(), Some(WorkerOutputUpdate::Finished { .. })));
    let chunks = updates
        .iter()
        .filter_map(|update| match update {
            WorkerOutputUpdate::Chunk { text, .. } => Some(text),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert!(!chunks.is_empty());
    assert!(chunks.iter().all(|text| {
        !text.as_str().is_empty() && text.as_str().len() <= MAX_WORKER_OUTPUT_CHUNK_BYTES
    }));
    updates
}

fn stream_text(updates: &[WorkerOutputUpdate], stream: WorkerStream) -> String {
    let chunks = updates
        .iter()
        .filter_map(|update| match update {
            WorkerOutputUpdate::Chunk { stream: actual, text } if *actual == stream => {
                Some(text.as_str())
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    assert!(!chunks.is_empty());
    chunks.concat()
}

#[tokio::test]
async fn split_each_utf8_boundary_keeps_streams_independent() {
    let mut cases = 0;
    for scalar in UTF8_SCALARS {
        for split in 1..scalar.len() {
            let frames = vec![
                (WorkerStream::Stdout, scalar.as_bytes()[..split].to_vec()),
                (WorkerStream::Stderr, b"error ".to_vec()),
                (WorkerStream::Stderr, FOUR_BYTE_SCALAR.as_bytes()[..split].to_vec()),
                (WorkerStream::Stdout, scalar.as_bytes()[split..].to_vec()),
                (WorkerStream::Stderr, FOUR_BYTE_SCALAR.as_bytes()[split..].to_vec()),
            ];
            let updates = collect(frames, MAX_WORKER_OUTPUT_UPDATES, false).await;
            assert_eq!(stream_text(&updates, WorkerStream::Stdout), scalar);
            assert_eq!(
                stream_text(&updates, WorkerStream::Stderr),
                format!("error {FOUR_BYTE_SCALAR}")
            );
            cases += 1;
        }
    }
    assert_eq!(cases, UTF8_SCALARS.iter().map(|scalar| scalar.len() - 1).sum::<usize>());
    assert!(cases >= 6);
}

#[tokio::test]
async fn truncation_finalizes_both_utf8_tails_before_notice() {
    let mut frames = Vec::new();
    for byte in &FOUR_BYTE_SCALAR.as_bytes()[..FOUR_BYTE_SCALAR.len() - 1] {
        frames.push((WorkerStream::Stdout, vec![*byte]));
        frames.push((WorkerStream::Stderr, vec![*byte]));
    }
    assert!(frames.len() >= STREAM_COUNT);
    let updates = collect(frames, MIN_GUEST_OUTPUT_UPDATES, true).await;
    assert_eq!(updates.len(), STREAM_COUNT + CONTROL_UPDATES);
    assert_eq!(stream_text(&updates, WorkerStream::Stdout), REPLACEMENT);
    assert_eq!(stream_text(&updates, WorkerStream::Stderr), REPLACEMENT);
    assert!(matches!(updates[STREAM_COUNT], WorkerOutputUpdate::Truncated { .. }));
}
