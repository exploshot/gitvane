use agents::microvm::protocol::{
    ChannelQueues, FRAME_LENGTH_PREFIX_BYTES, FRAME_METADATA_BYTES, FrameLimits, GuestChannel,
    GuestFrame, GuestHandshake, HOST_NONCE_BYTES, MANIFEST_DIGEST_HEX_BYTES,
    MAX_QUEUE_FRAMES_PER_CHANNEL, PROTOCOL_VERSION, QueueLimits, StdioChannel,
};
use shared_errors::{Error, MicroVmRefusal, MicroVmSessionId, MicroVmStage};

const CHANNEL_COUNT: usize = 6;
const SESSION_ID: &str = "0123456789abcdef0123456789abcdef";
const OTHER_SESSION_ID: &str = "fedcba9876543210fedcba9876543210";
const VERSION_OFFSET: usize = FRAME_LENGTH_PREFIX_BYTES;
const CHANNEL_OFFSET: usize = FRAME_LENGTH_PREFIX_BYTES + 1;

fn frame(channel: GuestChannel, payload: &[u8]) -> GuestFrame {
    GuestFrame::new(channel, payload.to_vec(), FrameLimits::default()).expect("valid frame")
}

fn assert_stream_refusal(result: shared_errors::Result<GuestFrame>) {
    assert!(matches!(
        result,
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Stream,
            reason: MicroVmRefusal::InvalidGuestProtocol,
        })
    ));
}

fn handshake() -> GuestHandshake {
    GuestHandshake {
        version: PROTOCOL_VERSION,
        session_id: MicroVmSessionId::try_from(SESSION_ID.to_owned()).expect("session"),
        nonce: vec![0x5a; HOST_NONCE_BYTES],
        manifest_digest: "a".repeat(MANIFEST_DIGEST_HEX_BYTES),
    }
}

fn assert_handshake_refusal(
    handshake: &GuestHandshake,
    session: &MicroVmSessionId,
    nonce: &[u8],
    manifest: &str,
) {
    assert!(matches!(
        handshake.verify(session, nonce, manifest),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Handshake,
            reason: MicroVmRefusal::InvalidGuestProtocol,
        })
    ));
}

#[test]
fn every_channel_round_trips_with_exact_payload() {
    let channels = [
        GuestChannel::Stdio(StdioChannel::Stdout),
        GuestChannel::Stdio(StdioChannel::Stderr),
        GuestChannel::Stdio(StdioChannel::Stdin),
        GuestChannel::Control,
        GuestChannel::Mcp,
        GuestChannel::Egress,
    ];
    assert!(channels.len() >= 4);
    assert_eq!(channels.len(), CHANNEL_COUNT);
    for channel in channels {
        let original = frame(channel, &[0, 0xff, 0x80, 0]);
        let bytes = original.encode(FrameLimits::default()).expect("encode");
        assert_eq!(GuestFrame::decode(&bytes, FrameLimits::default()).expect("decode"), original);
    }
}

#[test]
fn malformed_length_prefix_and_body_are_refused() {
    assert_stream_refusal(GuestFrame::decode(&[], FrameLimits::default()));
    assert_stream_refusal(GuestFrame::decode(&[0], FrameLimits::default()));
    let mut bytes =
        frame(GuestChannel::Control, b"ok").encode(FrameLimits::default()).expect("encode");
    bytes[..FRAME_LENGTH_PREFIX_BYTES].copy_from_slice(&1_u32.to_be_bytes());
    assert_stream_refusal(GuestFrame::decode(&bytes, FrameLimits::default()));
}

#[test]
fn truncated_and_trailing_frame_bytes_are_refused() {
    let mut bytes =
        frame(GuestChannel::Mcp, b"bytes").encode(FrameLimits::default()).expect("encode");
    let truncated = &bytes[..bytes.len() - 1];
    assert_stream_refusal(GuestFrame::decode(truncated, FrameLimits::default()));
    bytes.push(0);
    assert_stream_refusal(GuestFrame::decode(&bytes, FrameLimits::default()));
}

#[test]
fn unknown_version_is_refused() {
    let mut bytes =
        frame(GuestChannel::Control, b"hello").encode(FrameLimits::default()).expect("encode");
    bytes[VERSION_OFFSET] = PROTOCOL_VERSION + 1;
    assert_stream_refusal(GuestFrame::decode(&bytes, FrameLimits::default()));
}

#[test]
fn unknown_channel_is_refused() {
    let mut bytes =
        frame(GuestChannel::Control, b"hello").encode(FrameLimits::default()).expect("encode");
    bytes[CHANNEL_OFFSET] = u8::MAX;
    assert_stream_refusal(GuestFrame::decode(&bytes, FrameLimits::default()));
}

#[test]
fn oversized_payload_and_declared_length_are_refused() {
    let limits = FrameLimits::new(FRAME_METADATA_BYTES).expect("small limit");
    let oversized = frame(GuestChannel::Egress, &[1; FRAME_METADATA_BYTES + 1]);
    assert!(matches!(
        oversized.encode(limits),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Stream,
            reason: MicroVmRefusal::InvalidGuestProtocol,
        })
    ));
    let mut bytes = oversized.encode(FrameLimits::default()).expect("encode");
    bytes[..FRAME_LENGTH_PREFIX_BYTES].copy_from_slice(&u32::MAX.to_be_bytes());
    assert_stream_refusal(GuestFrame::decode(&bytes, limits));
}

#[test]
fn handshake_accepts_matching_session_nonce_and_manifest() {
    let proof = handshake();
    assert!(proof.verify(&proof.session_id, &proof.nonce, &proof.manifest_digest).is_ok());
}

#[test]
fn handshake_rejects_wrong_version_session_nonce_and_manifest() {
    let proof = handshake();
    let mut wrong_version = proof.clone();
    wrong_version.version = PROTOCOL_VERSION + 1;
    assert_handshake_refusal(
        &wrong_version,
        &proof.session_id,
        &proof.nonce,
        &proof.manifest_digest,
    );
    let other_session = MicroVmSessionId::try_from(OTHER_SESSION_ID.to_owned()).expect("session");
    assert_handshake_refusal(&proof, &other_session, &proof.nonce, &proof.manifest_digest);
    let wrong_nonce = vec![0xa5; HOST_NONCE_BYTES];
    assert_handshake_refusal(&proof, &proof.session_id, &wrong_nonce, &proof.manifest_digest);
    let wrong_manifest = "b".repeat(MANIFEST_DIGEST_HEX_BYTES);
    assert_handshake_refusal(&proof, &proof.session_id, &proof.nonce, &wrong_manifest);
}

#[test]
fn malformed_handshake_identity_bytes_are_refused() {
    let proof = handshake();
    let short_nonce = &proof.nonce[..HOST_NONCE_BYTES - 1];
    assert_handshake_refusal(&proof, &proof.session_id, short_nonce, &proof.manifest_digest);
    let uppercase_manifest = "A".repeat(MANIFEST_DIGEST_HEX_BYTES);
    assert_handshake_refusal(&proof, &proof.session_id, &proof.nonce, &uppercase_manifest);
}

#[test]
fn saturated_stdout_does_not_block_control_or_other_stdio() {
    let limits =
        QueueLimits { stdio_frames: 1, control_frames: 1, mcp_frames: 1, egress_frames: 1 };
    let mut queues = ChannelQueues::new(limits).expect("queue limits");
    let stdout = GuestChannel::Stdio(StdioChannel::Stdout);
    let stderr = GuestChannel::Stdio(StdioChannel::Stderr);
    let control = GuestChannel::Control;
    assert!(queues.try_push(frame(stdout, b"first")).is_ok());
    let retry = frame(stdout, b"retry");
    assert_eq!(queues.try_push(retry.clone()), Err(retry));
    assert!(queues.try_push(frame(control, b"stop")).is_ok());
    assert!(queues.try_push(frame(stderr, b"error")).is_ok());
    assert_eq!(queues.len(stdout), 1);
    assert_eq!(queues.pop(control).expect("control").payload(), b"stop");
    assert_eq!(queues.pop(stderr).expect("stderr").payload(), b"error");
    assert_eq!(queues.pop(stdout).expect("stdout").payload(), b"first");
}

#[test]
fn zero_or_excessive_queue_limits_are_refused() {
    let mut limits = QueueLimits { control_frames: 0, ..QueueLimits::default() };
    assert!(matches!(
        ChannelQueues::new(limits),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Stream,
            reason: MicroVmRefusal::InvalidGuestProtocol,
        })
    ));
    limits.control_frames = MAX_QUEUE_FRAMES_PER_CHANNEL + 1;
    assert!(matches!(
        ChannelQueues::new(limits),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Stream,
            reason: MicroVmRefusal::InvalidGuestProtocol,
        })
    ));
}
