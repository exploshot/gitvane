use std::io::{self, Read};

use agents::microvm::protocol::{
    ChannelQueues, FRAME_LENGTH_PREFIX_BYTES, FRAME_METADATA_BYTES, FRAME_SEQUENCE_BYTES,
    FrameLimits, GuestChannel, GuestFrame, GuestFrameValidator, GuestHandshake, HOST_NONCE_BYTES,
    MANIFEST_DIGEST_HEX_BYTES, MAX_QUEUE_FRAMES_PER_CHANNEL, MountReport, PROTOCOL_VERSION,
    QueueLimits, SESSION_ID_BYTES, SHARE_FILESYSTEM, SHARE_MOUNT_POINT, SHARE_TAG, StdioChannel,
};
use shared_errors::{Error, MicroVmRefusal, MicroVmSessionId, MicroVmStage};

const CHANNEL_COUNT: usize = 6;
const SESSION_ID: &str = "0123456789abcdef0123456789abcdef";
const OTHER_SESSION_ID: &str = "fedcba9876543210fedcba9876543210";
const VERSION_OFFSET: usize = FRAME_LENGTH_PREFIX_BYTES;
const CHANNEL_OFFSET: usize = FRAME_LENGTH_PREFIX_BYTES + 1;

fn frame(channel: GuestChannel, payload: &[u8]) -> GuestFrame {
    GuestFrame::new(
        channel,
        MicroVmSessionId::try_from(SESSION_ID.to_owned()).expect("session"),
        [0x5a; HOST_NONCE_BYTES],
        1,
        payload.to_vec(),
        FrameLimits::default(),
    )
    .expect("valid frame")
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
        mount_root: None,
    }
}

fn mount_report() -> MountReport {
    MountReport {
        mount_point: SHARE_MOUNT_POINT.to_owned(),
        filesystem: SHARE_FILESYSTEM.to_owned(),
        tag: SHARE_TAG.to_owned(),
        challenge: "a5".repeat(HOST_NONCE_BYTES),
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
        let session_start = FRAME_LENGTH_PREFIX_BYTES + 2;
        let nonce_start = session_start + SESSION_ID_BYTES;
        let sequence_start = nonce_start + HOST_NONCE_BYTES;
        assert_eq!(&bytes[session_start..nonce_start], SESSION_ID.as_bytes());
        assert_eq!(&bytes[nonce_start..sequence_start], &[0x5a; HOST_NONCE_BYTES]);
        assert_eq!(
            &bytes[sequence_start..sequence_start + FRAME_SEQUENCE_BYTES],
            &1_u64.to_be_bytes()
        );
        assert_eq!(GuestFrame::decode(&bytes, FrameLimits::default()).expect("decode"), original);
    }
}

#[test]
fn guest_session_hello_matches_c_service_golden_bytes() {
    let payload = format!("hello:{}", "a".repeat(MANIFEST_DIGEST_HEX_BYTES * 2));
    let original = frame(GuestChannel::Control, payload.as_bytes());
    let bytes = include_bytes!("../fixtures/guest_session_hello.bin");
    assert_eq!(original.encode(FrameLimits::default()).expect("encode"), bytes);
    assert_eq!(GuestFrame::decode(bytes, FrameLimits::default()).expect("decode"), original);
}

#[test]
fn guest_session_output_registration_matches_c_service_golden_bytes() {
    let original = frame(GuestChannel::Control, b"output");
    let bytes = include_bytes!("../fixtures/guest_session_output.bin");
    assert_eq!(original.encode(FrameLimits::default()).expect("encode"), bytes);
    assert_eq!(GuestFrame::decode(bytes, FrameLimits::default()).expect("decode"), original);
}

#[test]
fn large_egress_frame_does_not_expand_stdio_or_control_limits() {
    const LARGE_EGRESS_BYTES: usize = 128 * 1024;
    let payload = vec![b'x'; LARGE_EGRESS_BYTES];
    assert!(payload.len() > FrameLimits::default().max_payload_bytes());
    let egress = GuestFrame::new(
        GuestChannel::Egress,
        MicroVmSessionId::try_from(SESSION_ID.to_owned()).expect("session"),
        [0x5a; HOST_NONCE_BYTES],
        1,
        payload.clone(),
        FrameLimits::egress(),
    )
    .expect("large egress");
    let bytes = egress.encode(FrameLimits::egress()).expect("encoded egress");
    assert_eq!(GuestFrame::decode(&bytes, FrameLimits::egress()).expect("decoded egress"), egress);
    assert_stream_refusal(GuestFrame::decode(&bytes, FrameLimits::default()));
    assert_stream_refusal(GuestFrame::new(
        GuestChannel::Control,
        MicroVmSessionId::try_from(SESSION_ID.to_owned()).expect("session"),
        [0x5a; HOST_NONCE_BYTES],
        1,
        payload,
        FrameLimits::egress(),
    ));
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
fn unknown_version_is_refused() -> shared_errors::Result<()> {
    let mut bytes = frame(GuestChannel::Control, b"hello").encode(FrameLimits::default())?;
    bytes[VERSION_OFFSET] = PROTOCOL_VERSION + 1;
    assert_version_skew(GuestFrame::decode(&bytes, FrameLimits::default()), MicroVmStage::Stream);
    Ok(())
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
fn handshake_rejects_wrong_session_nonce_and_manifest() {
    let proof = handshake();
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
fn malformed_mount_root_report_is_mount_mismatch() {
    let mut proof = serde_json::to_value(handshake()).expect("handshake value");
    proof["mount_root"] = serde_json::json!({ "device": 1, "inode": 1 });
    let payload = serde_json::to_vec(&proof).expect("handshake payload");
    assert!(matches!(
        GuestHandshake::decode(&payload),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Mount,
            reason: MicroVmRefusal::ShareMountMismatch,
        })
    ));
    let mut missing = serde_json::to_value(handshake()).expect("handshake value");
    assert!(missing.as_object_mut().expect("handshake object").remove("mount_root").is_some());
    let missing = GuestHandshake::decode(&serde_json::to_vec(&missing).expect("missing root"))
        .expect("handshake without root");
    assert!(matches!(
        missing.verify_mount_root(&"a5".repeat(HOST_NONCE_BYTES)),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Mount,
            reason: MicroVmRefusal::ShareMountMismatch,
        })
    ));
}

#[test]
fn guest_mount_report_fixture_requires_matching_challenge_and_mount_fields() {
    let expected: MountReport =
        serde_json::from_str(include_str!("../fixtures/guest_mount_report.json"))
            .expect("mount report fixture");
    assert_eq!(expected, mount_report());
    let mut proof = handshake();
    proof.mount_root = Some(expected);
    assert!(proof.verify_mount_root(&"a5".repeat(HOST_NONCE_BYTES)).is_ok());
    for field in ["mount_point", "filesystem", "tag", "challenge"] {
        let mut payload = serde_json::to_value(&proof).expect("handshake value");
        payload["mount_root"][field] = serde_json::json!("wrong");
        let changed = GuestHandshake::decode(&serde_json::to_vec(&payload).expect("payload"))
            .expect("changed report");
        assert!(matches!(
            changed.verify_mount_root(&"a5".repeat(HOST_NONCE_BYTES)),
            Err(Error::MicroVmRefused {
                stage: MicroVmStage::Mount,
                reason: MicroVmRefusal::ShareMountMismatch,
            })
        ));
    }
    assert!(matches!(
        proof.verify_mount_root(&"5a".repeat(HOST_NONCE_BYTES)),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Mount,
            reason: MicroVmRefusal::ShareMountMismatch,
        })
    ));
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

#[test]
fn frames_bind_session_nonce_and_strictly_increasing_sequence() {
    let session = MicroVmSessionId::try_from(SESSION_ID.to_owned()).expect("session");
    let mut validator = GuestFrameValidator::new(session.clone(), [0x5a; HOST_NONCE_BYTES]);
    let first = frame(GuestChannel::Control, b"first");
    assert!(validator.accept(&first).is_ok());
    assert_stream_refusal(validator.accept(&first).map(|()| first.clone()));
    let wrong_session = GuestFrame::new(
        GuestChannel::Control,
        MicroVmSessionId::try_from(OTHER_SESSION_ID.to_owned()).expect("other session"),
        [0x5a; HOST_NONCE_BYTES],
        2,
        vec![],
        FrameLimits::default(),
    )
    .expect("frame");
    assert_stream_refusal(validator.accept(&wrong_session).map(|()| wrong_session.clone()));
    let wrong_nonce = GuestFrame::new(
        GuestChannel::Control,
        session.clone(),
        [0xa5; HOST_NONCE_BYTES],
        2,
        vec![],
        FrameLimits::default(),
    )
    .expect("frame");
    assert_stream_refusal(validator.accept(&wrong_nonce).map(|()| wrong_nonce.clone()));
    let second = GuestFrame::new(
        GuestChannel::Control,
        session,
        [0x5a; HOST_NONCE_BYTES],
        2,
        vec![],
        FrameLimits::default(),
    )
    .expect("frame");
    assert!(validator.accept(&second).is_ok());
}

#[test]
fn malformed_session_and_zero_sequence_are_refused_on_wire() {
    let mut bytes =
        frame(GuestChannel::Mcp, b"payload").encode(FrameLimits::default()).expect("encode");
    let session_offset = FRAME_LENGTH_PREFIX_BYTES + 2;
    bytes[session_offset] = b'Z';
    assert_stream_refusal(GuestFrame::decode(&bytes, FrameLimits::default()));
    bytes[session_offset] = b'0';
    let sequence_offset = session_offset + SESSION_ID_BYTES + HOST_NONCE_BYTES;
    bytes[sequence_offset..sequence_offset + FRAME_SEQUENCE_BYTES].fill(0);
    assert_stream_refusal(GuestFrame::decode(&bytes, FrameLimits::default()));
}

struct Fragmented<'a> {
    bytes: &'a [u8],
}

impl Read for Fragmented<'_> {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        if self.bytes.is_empty() {
            return Ok(0);
        }
        let count = output.len().min(1);
        output[..count].copy_from_slice(&self.bytes[..count]);
        self.bytes = &self.bytes[count..];
        Ok(count)
    }
}

#[test]
fn fragmented_duplex_frames_are_read_in_order() {
    let first = frame(GuestChannel::Stdio(StdioChannel::Stdout), b"one");
    let second = frame(GuestChannel::Control, b"stop");
    let mut bytes = first.encode(FrameLimits::default()).expect("first");
    bytes.extend(second.encode(FrameLimits::default()).expect("second"));
    let mut reader = Fragmented { bytes: &bytes };
    assert_eq!(
        GuestFrame::read_from(&mut reader, FrameLimits::default()).expect("read first"),
        first
    );
    assert_eq!(
        GuestFrame::read_from(&mut reader, FrameLimits::default()).expect("read second"),
        second
    );
    assert!(matches!(
        GuestFrame::read_from(&mut reader, FrameLimits::default()),
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Stream,
            reason: MicroVmRefusal::GuestStreamClosed,
        })
    ));
}

#[test]
fn oversized_prefix_is_refused_before_reading_body() {
    let prefix = u32::MAX.to_be_bytes();
    let mut reader = Fragmented { bytes: &prefix };
    assert_stream_refusal(GuestFrame::read_from(&mut reader, FrameLimits::default()));
}

#[test]
fn independent_channels_accept_out_of_order_delivery() {
    let session = MicroVmSessionId::try_from(SESSION_ID.to_owned()).expect("session");
    let mut validator = GuestFrameValidator::new(session.clone(), [0x5a; HOST_NONCE_BYTES]);
    let stdout = GuestFrame::new(
        GuestChannel::Stdio(StdioChannel::Stdout),
        session.clone(),
        [0x5a; HOST_NONCE_BYTES],
        2,
        vec![],
        FrameLimits::default(),
    )
    .expect("stdout");
    let control = GuestFrame::new(
        GuestChannel::Control,
        session,
        [0x5a; HOST_NONCE_BYTES],
        1,
        vec![],
        FrameLimits::default(),
    )
    .expect("control");
    assert!(validator.accept(&stdout).is_ok());
    assert!(validator.accept(&control).is_ok());
    assert_stream_refusal(validator.accept(&control).map(|()| control.clone()));
}

#[test]
fn invalid_header_is_rejected_before_reading_payload() {
    let mut bytes =
        frame(GuestChannel::Control, b"unread").encode(FrameLimits::default()).expect("encode");
    bytes[VERSION_OFFSET] = PROTOCOL_VERSION + 1;
    let mut reader = Fragmented { bytes: &bytes };
    assert_version_skew(
        GuestFrame::read_from(&mut reader, FrameLimits::default()),
        MicroVmStage::Stream,
    );
    assert_eq!(reader.bytes, b"unread");
}

fn assert_version_skew<T: std::fmt::Debug>(result: shared_errors::Result<T>, stage: MicroVmStage) {
    assert!(matches!(
        result,
        Err(Error::MicroVmRefused {
            stage: actual_stage,
            reason: MicroVmRefusal::GuestProtocolVersionSkew { expected, observed },
        }) if actual_stage == stage && expected == PROTOCOL_VERSION && observed == PROTOCOL_VERSION + 1
    ));
}

#[test]
fn handshake_version_skew_retains_expected_and_observed_versions() {
    let mut proof = handshake();
    proof.version = PROTOCOL_VERSION + 1;
    assert_version_skew(
        proof.verify(&proof.session_id, &proof.nonce, &proof.manifest_digest),
        MicroVmStage::Handshake,
    );
}

#[test]
fn handshake_version_skew_precedes_version_dependent_payload_schema()
-> std::result::Result<(), serde_json::Error> {
    let payload = serde_json::to_vec(&serde_json::json!({ "version": PROTOCOL_VERSION + 1 }))?;
    assert_version_skew(GuestHandshake::decode(&payload), MicroVmStage::Handshake);
    Ok(())
}

#[test]
fn stream_eof_is_distinct_from_protocol_rejection() -> shared_errors::Result<()> {
    let bytes = frame(GuestChannel::Control, b"terminal").encode(FrameLimits::default())?;
    let mut population = 0;
    for length in 0..bytes.len() {
        let mut reader = &bytes[..length];
        assert!(matches!(
            GuestFrame::read_from(&mut reader, FrameLimits::default()),
            Err(Error::MicroVmRefused {
                stage: MicroVmStage::Stream,
                reason: MicroVmRefusal::GuestStreamClosed,
            })
        ));
        population += 1;
    }
    assert!(population > FRAME_LENGTH_PREFIX_BYTES + FRAME_METADATA_BYTES);
    Ok(())
}
