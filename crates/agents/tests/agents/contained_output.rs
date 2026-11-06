use super::*;
use agents::MAX_WORKER_OUTPUT_UPDATES;
use agents::microvm::task_protocol::{MAX_OUTPUT_BYTES, MIN_GUEST_OUTPUT_UPDATES};
use shared_types::remote_workers::MAX_WORKER_OUTPUT_CHUNK_BYTES;

const UTF8_SCALARS: [&str; 3] = ["¢", "€", "🦀"];
const FOUR_BYTE_SCALAR: &str = "🦀";
const REPLACEMENT: &str = "\u{fffd}";
const STREAM_COUNT: usize = 2;
const CONTROL_UPDATES: usize = 2;
const TWO_FRAME_UPDATES: usize = 4;
const EXPECTED_TWO_FRAME_CHUNKS: usize = 3;
const READY_PREFIX: &str = "ready ";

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

fn bounded_text(length: usize, scalar: &str) -> String {
    let mut text = scalar.repeat(length / scalar.len());
    text.push_str(&"x".repeat(length % scalar.len()));
    assert_eq!(text.len(), length);
    text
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
async fn bytewise_utf8_tail_is_replaced_once_at_exit() {
    let mut cases = 0;
    for tail_len in 1..FOUR_BYTE_SCALAR.len() {
        let frames = FOUR_BYTE_SCALAR.as_bytes()[..tail_len]
            .iter()
            .map(|byte| (WorkerStream::Stdout, vec![*byte]))
            .collect();
        let updates = collect(frames, MAX_WORKER_OUTPUT_UPDATES, false).await;
        assert_eq!(stream_text(&updates, WorkerStream::Stdout), REPLACEMENT);
        assert_eq!(updates.len(), CONTROL_UPDATES);
        cases += 1;
    }
    assert!(cases >= 3);
}

#[tokio::test]
async fn invalid_sequence_after_carried_tail_is_replaced_once() {
    let frames = vec![
        (WorkerStream::Stdout, vec![0xf0]),
        (WorkerStream::Stdout, vec![0x9f]),
        (WorkerStream::Stdout, b"!\xffend".to_vec()),
    ];
    let updates = collect(frames, MAX_WORKER_OUTPUT_UPDATES, false).await;
    assert_eq!(
        stream_text(&updates, WorkerStream::Stdout),
        format!("{REPLACEMENT}!{REPLACEMENT}end")
    );
}

#[tokio::test]
async fn two_full_utf8_frames_fit_three_text_updates() {
    let expected = format!(
        "{}{FOUR_BYTE_SCALAR}{}",
        "a".repeat(MAX_WORKER_OUTPUT_CHUNK_BYTES - 1),
        "b".repeat(MAX_WORKER_OUTPUT_CHUNK_BYTES - FOUR_BYTE_SCALAR.len() + 1),
    );
    let frames = expected
        .as_bytes()
        .chunks(MAX_WORKER_OUTPUT_CHUNK_BYTES)
        .map(|bytes| (WorkerStream::Stdout, bytes.to_vec()))
        .collect::<Vec<_>>();
    assert_eq!(frames.len(), STREAM_COUNT);
    assert!(frames.iter().all(|(_, bytes)| bytes.len() == MAX_WORKER_OUTPUT_CHUNK_BYTES));
    let updates = collect(frames, TWO_FRAME_UPDATES, false).await;
    assert_eq!(updates.len(), EXPECTED_TWO_FRAME_CHUNKS + 1);
    assert_eq!(stream_text(&updates, WorkerStream::Stdout), expected);
}

#[tokio::test]
async fn full_byte_budget_with_interleaved_utf8_fits_minimum_updates() {
    let stdout = bounded_text(MAX_OUTPUT_BYTES / STREAM_COUNT, "€");
    let stderr = bounded_text(MAX_OUTPUT_BYTES - stdout.len(), "¢€");
    let frames = stdout
        .as_bytes()
        .chunks(MAX_WORKER_OUTPUT_CHUNK_BYTES)
        .zip(stderr.as_bytes().chunks(MAX_WORKER_OUTPUT_CHUNK_BYTES))
        .flat_map(|(out, err)| {
            [(WorkerStream::Stdout, out.to_vec()), (WorkerStream::Stderr, err.to_vec())]
        })
        .collect::<Vec<_>>();
    assert!(frames.len() >= MAX_OUTPUT_BYTES / MAX_WORKER_OUTPUT_CHUNK_BYTES);
    assert_eq!(frames.iter().map(|(_, bytes)| bytes.len()).sum::<usize>(), MAX_OUTPUT_BYTES);
    let updates = collect(frames, MIN_GUEST_OUTPUT_UPDATES, true).await;
    assert_eq!(stream_text(&updates, WorkerStream::Stdout), stdout);
    assert_eq!(stream_text(&updates, WorkerStream::Stderr), stderr);
    assert!(matches!(
        updates[updates.len() - CONTROL_UPDATES],
        WorkerOutputUpdate::Truncated { .. }
    ));
}

#[tokio::test]
async fn maximum_frame_budget_with_utf8_stays_bounded() {
    let frame_limit = MAX_WORKER_OUTPUT_UPDATES - CONTROL_UPDATES;
    let full_frames = MAX_OUTPUT_BYTES / MAX_WORKER_OUTPUT_CHUNK_BYTES;
    let small_frames = frame_limit - full_frames - 1;
    let stdout = "a".repeat(small_frames) + &bounded_text(MAX_OUTPUT_BYTES - small_frames - 1, "€");
    let mut frames = stdout.as_bytes()[..small_frames]
        .iter()
        .map(|byte| (WorkerStream::Stdout, vec![*byte]))
        .collect::<Vec<_>>();
    frames.extend(
        stdout.as_bytes()[small_frames..]
            .chunks(MAX_WORKER_OUTPUT_CHUNK_BYTES)
            .map(|bytes| (WorkerStream::Stdout, bytes.to_vec())),
    );
    frames.push((WorkerStream::Stderr, b"!".to_vec()));
    assert_eq!(frames.len(), frame_limit);
    assert_eq!(frames.iter().map(|(_, bytes)| bytes.len()).sum::<usize>(), MAX_OUTPUT_BYTES);
    let updates = collect(frames, MAX_WORKER_OUTPUT_UPDATES, true).await;
    assert_eq!(stream_text(&updates, WorkerStream::Stdout), stdout);
    assert_eq!(stream_text(&updates, WorkerStream::Stderr), "!");
    assert!(matches!(
        updates[updates.len() - CONTROL_UPDATES],
        WorkerOutputUpdate::Truncated { .. }
    ));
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

#[tokio::test]
async fn short_complete_prefix_is_delivered_before_continuation() {
    let fixture = Fixture::new(None);
    let (service, worktree) = contained_service(&fixture);
    let (sender, events) = mpsc::channel(CONTAINED_OUTPUT_CAPACITY);
    let split = FOUR_BYTE_SCALAR.len() - 1;
    let mut first = READY_PREFIX.as_bytes().to_vec();
    first.extend_from_slice(&FOUR_BYTE_SCALAR.as_bytes()[..split]);
    sender.send(event(FIRST_EVENT_SEQUENCE, WorkerStream::Stdout, first)).await.expect("prefix");
    let (backend, _, _, _) = contained_backend(true, events, clean_contained_report(), None, false);
    let (worker, mut output) = start_owned_contained_worker(
        service,
        worktree,
        CONTAINED_OWNER,
        CONTAINED_TASK,
        contained_timing(),
        contained_task_with_output_updates(
            CONTAINED_RUNTIME,
            CONTAINED_WAIT,
            MAX_WORKER_OUTPUT_UPDATES,
        ),
        backend,
    )
    .expect("worker");
    let first = tokio::time::timeout(CONTAINED_WAIT, output.recv()).await.expect("live output");
    assert!(matches!(first, Some(WorkerOutputUpdate::Chunk { stream: WorkerStream::Stdout, text })
        if text.as_str() == READY_PREFIX));
    sender
        .send(event(
            EXIT_EVENT_SEQUENCE,
            WorkerStream::Stdout,
            FOUR_BYTE_SCALAR.as_bytes()[split..].to_vec(),
        ))
        .await
        .expect("continuation");
    sender
        .send(SessionEvent::Exited {
            sequence: EXIT_EVENT_SEQUENCE + 1,
            outcome: GuestExit::Code { code: SUCCESS_EXIT_CODE },
        })
        .await
        .expect("exit");
    let next = tokio::time::timeout(CONTAINED_WAIT, output.recv()).await.expect("continued output");
    assert!(matches!(next, Some(WorkerOutputUpdate::Chunk { stream: WorkerStream::Stdout, text })
        if text.as_str() == FOUR_BYTE_SCALAR));
    let completion = tokio::time::timeout(CONTAINED_WAIT, worker.wait()).await.expect("completion");
    assert_eq!(
        completion.outcome.expect("outcome"),
        WorkerOutcome::Exited { code: SUCCESS_EXIT_CODE as u8 }
    );
    assert!(matches!(output.try_recv(), Ok(WorkerOutputUpdate::Finished { .. })));
}

#[tokio::test]
async fn session_failure_flushes_buffered_text_and_one_dangling_tail() {
    let fixture = Fixture::new(None);
    let (service, worktree) = contained_service(&fixture);
    let (sender, events) = mpsc::channel(CONTAINED_OUTPUT_CAPACITY);
    let mut first = READY_PREFIX.as_bytes().to_vec();
    first.push(FOUR_BYTE_SCALAR.as_bytes()[0]);
    sender.send(event(FIRST_EVENT_SEQUENCE, WorkerStream::Stdout, first)).await.expect("prefix");
    sender
        .send(event(
            EXIT_EVENT_SEQUENCE,
            WorkerStream::Stdout,
            FOUR_BYTE_SCALAR.as_bytes()[1..FOUR_BYTE_SCALAR.len() - 1].to_vec(),
        ))
        .await
        .expect("incomplete continuation");
    drop(sender);
    let (backend, _, _, _) = contained_backend(true, events, clean_contained_report(), None, false);
    let (worker, mut output) = start_owned_contained_worker(
        service,
        worktree,
        CONTAINED_OWNER,
        CONTAINED_TASK,
        contained_timing(),
        contained_task(),
        backend,
    )
    .expect("worker");
    let completion = tokio::time::timeout(CONTAINED_WAIT, worker.wait()).await.expect("completion");
    assert!(completion.teardown_confirmed);
    assert!(matches!(
        completion.outcome,
        Err(shared_errors::WorkerProcessWaitError {
            error: WorkerError::Operation(Error::MicroVmRefused {
                stage: MicroVmStage::Stream,
                reason: MicroVmRefusal::InvalidGuestProtocol,
            }),
            ..
        })
    ));
    assert!(
        matches!(output.try_recv(), Ok(WorkerOutputUpdate::Chunk { stream: WorkerStream::Stdout, text })
        if text.as_str() == format!("{READY_PREFIX}{REPLACEMENT}"))
    );
    assert!(output.try_recv().is_err());
}
