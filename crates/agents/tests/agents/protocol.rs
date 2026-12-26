use std::io::{self, Read};

use agents::microvm::protocol::{
    FRAME_LENGTH_PREFIX_BYTES, FRAME_METADATA_BYTES, FRAME_SEQUENCE_BYTES, FrameLimits,
    GuestChannel, GuestFrame, GuestFrameValidator, GuestHandshake, HOST_NONCE_BYTES,
    MANIFEST_DIGEST_HEX_BYTES, MountReport, PROTOCOL_VERSION, SESSION_ID_BYTES, SHARE_FILESYSTEM,
    SHARE_MOUNT_POINT, SHARE_TAG, StdioChannel,
};
use shared_errors::{Error, MicroVmRefusal, MicroVmSessionId, MicroVmStage};

const CHANNEL_COUNT: usize = 7;
const GUEST_SHELL: &str = include_str!("../../../../nix/guest-shell.h");
const SESSION_ID: &str = "0123456789abcdef0123456789abcdef";
const OTHER_SESSION_ID: &str = "fedcba9876543210fedcba9876543210";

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
        GuestChannel::Shell,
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
fn guest_shell_service_reads_the_shell_channel_byte() {
    let bytes =
        frame(GuestChannel::Shell, &[0, 24, 0, 80]).encode(FrameLimits::default()).expect("encode");
    let channel = bytes[FRAME_LENGTH_PREFIX_BYTES + 1];
    let define = format!("#define SHELL_FRAME_CHANNEL {channel}");
    assert_eq!(GUEST_SHELL.lines().filter(|line| *line == define).count(), 1);
    assert_eq!(bytes.len(), FRAME_LENGTH_PREFIX_BYTES + FRAME_METADATA_BYTES + 4);
}

#[test]
fn shell_frames_are_fenced_like_every_other_channel() {
    let session = MicroVmSessionId::try_from(SESSION_ID.to_owned()).expect("session");
    let mut validator = GuestFrameValidator::new(session, [0x5a; HOST_NONCE_BYTES]);
    let first = frame(GuestChannel::Shell, b"shell");
    assert!(validator.accept(&first).is_ok());
    assert_stream_refusal(validator.accept(&first).map(|()| first.clone()));
    assert!(validator.accept(&frame(GuestChannel::Egress, b"other")).is_ok());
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
fn handshake_version_skew_precedes_version_dependent_payload_schema()
-> std::result::Result<(), serde_json::Error> {
    let payload = serde_json::to_vec(&serde_json::json!({ "version": PROTOCOL_VERSION + 1 }))?;
    assert_version_skew(GuestHandshake::decode(&payload), MicroVmStage::Handshake);
    Ok(())
}
