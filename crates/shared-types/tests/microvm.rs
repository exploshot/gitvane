use serde_json::{Value, json};
use shared_errors::{Error, MicroVmRefusal, MicroVmStage};
use shared_types::microvm::{
    EgressDenyReason, EgressHost, EventBytes, GuestArchitecture, GuestExit, MAX_EGRESS_HOST_BYTES,
    MAX_SESSION_EVENT_BYTES, MicroVmState, ResidueKind, SessionDescription, SessionEvent,
    TeardownReport, TeardownResidue,
};
use shared_types::{AgentRunId, IsolationClass};

const RUN_HEX: &str = "0123456789abcdef0123456789abcdef";
const DIGEST: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
const TRUNCATED_BYTES: u64 = 4096;
const EVENT_VARIANTS: usize = 6;

fn run_id() -> AgentRunId {
    AgentRunId::try_from(RUN_HEX.to_owned()).unwrap()
}

#[test]
fn session_description_rejects_direct_process_and_invalid_digest() {
    let direct = SessionDescription::new(
        run_id(),
        IsolationClass::DirectProcess,
        GuestArchitecture::Aarch64,
        DIGEST.to_owned(),
    )
    .unwrap_err();
    assert!(matches!(
        direct,
        Error::MicroVmRefused {
            stage: MicroVmStage::Preflight,
            reason: MicroVmRefusal::InsufficientIsolation
        }
    ));
    let invalid = [
        "",
        "a",
        "G123",
        "/private/secret/image",
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        "gggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggg",
    ];
    assert!(invalid.iter().any(|digest| digest.is_empty()));
    assert!(invalid.iter().any(|digest| digest.starts_with('/')));
    assert!(invalid.iter().any(|digest| digest.len() == DIGEST.len() && digest.starts_with('g')));
    for digest in invalid {
        let error = SessionDescription::new(
            run_id(),
            IsolationClass::MicroVm,
            GuestArchitecture::X86_64,
            digest.to_owned(),
        )
        .unwrap_err();
        assert!(matches!(
            error,
            Error::MicroVmRefused {
                stage: MicroVmStage::Artifact,
                reason: MicroVmRefusal::InvalidGuestDigest
            }
        ));
        if digest.starts_with('/') {
            assert!(!error.to_string().contains(digest));
        }
    }
}

#[test]
fn session_description_round_trip_validates_wire_fields() {
    let session = SessionDescription::new(
        run_id(),
        IsolationClass::MicroVm,
        GuestArchitecture::X86_64,
        DIGEST.to_owned(),
    )
    .unwrap();
    assert_eq!(session.state, MicroVmState::Preparing);
    assert_eq!(session.isolation(), IsolationClass::MicroVm);
    assert_eq!(session.guest_manifest_sha256(), DIGEST);
    assert_eq!(session.scratch_used_bytes, None);
    let wire = serde_json::to_value(&session).unwrap();
    assert!(wire["scratchUsedBytes"].is_null());
    assert_eq!(serde_json::from_value::<SessionDescription>(wire.clone()).unwrap(), session);
    let measured = session.clone().with_scratch_used_bytes(Some(TRUNCATED_BYTES));
    let measured_wire = serde_json::to_value(&measured).unwrap();
    assert_eq!(measured_wire["scratchUsedBytes"], TRUNCATED_BYTES);
    assert_eq!(serde_json::from_value::<SessionDescription>(measured_wire).unwrap(), measured);
    let malformed_fields = [
        ("isolation", json!("directProcess")),
        ("architecture", json!("arm64")),
        ("guestManifestSha256", json!("not-a-digest")),
        ("sessionId", json!("/private/secret")),
        ("runId", json!("")),
    ];
    assert!(malformed_fields.iter().any(|(field, _)| *field == "isolation"));
    assert!(malformed_fields.iter().any(|(field, _)| *field == "guestManifestSha256"));
    for (field, value) in malformed_fields {
        let mut malformed = wire.clone();
        malformed[field] = value;
        assert!(serde_json::from_value::<SessionDescription>(malformed).is_err());
    }
}

#[test]
fn event_and_teardown_round_trip_preserve_binary_bytes() {
    let bytes = vec![0, 0xff, 0x80, b'\n'];
    let events = [
        SessionEvent::Stdout { sequence: 1, bytes: EventBytes::try_from(bytes.clone()).unwrap() },
        SessionEvent::Stderr { sequence: 2, bytes: EventBytes::try_from(bytes).unwrap() },
        SessionEvent::OutputTruncated { sequence: 3, dropped_bytes: TRUNCATED_BYTES },
        SessionEvent::OutputFrameLimitExceeded { sequence: 4 },
        SessionEvent::EgressDenied {
            sequence: 5,
            host: EgressHost::try_from("example.invalid".to_owned()).unwrap(),
            reason: EgressDenyReason::HostNotAllowed,
        },
        SessionEvent::Exited { sequence: 6, outcome: GuestExit::Code { code: 0 } },
    ];
    assert_eq!(events.len(), EVENT_VARIANTS);
    assert!(events.iter().any(|event| matches!(event, SessionEvent::Stdout { .. })));
    assert!(events.iter().any(|event| matches!(event, SessionEvent::Exited { .. })));
    for event in events {
        let wire: Value = serde_json::to_value(&event).unwrap();
        assert_eq!(serde_json::from_value::<SessionEvent>(wire).unwrap(), event);
    }
    let session = SessionDescription::new(
        run_id(),
        IsolationClass::MicroVm,
        GuestArchitecture::Aarch64,
        DIGEST.to_owned(),
    )
    .unwrap();
    let report = TeardownReport {
        session_id: session.session_id,
        scratch_usage: shared_types::microvm::ScratchUsage::Measured(TRUNCATED_BYTES),
        guest_stopped: true,
        sidecars_reaped: true,
        mounts_released: true,
        overlay_removed: true,
        residue: vec![TeardownResidue {
            kind: ResidueKind::Mount,
            identifier: "mount-1".to_owned(),
        }],
    };
    let wire = serde_json::to_value(&report).unwrap();
    assert_eq!(wire["scratchUsage"]["measured"], TRUNCATED_BYTES);
    assert_eq!(wire["residue"][0]["kind"], "mount");
    assert_eq!(wire["residue"][0]["identifier"], "mount-1");
    assert_eq!(serde_json::from_value::<TeardownReport>(wire).unwrap(), report);
    let unavailable = TeardownReport {
        scratch_usage: shared_types::microvm::ScratchUsage::Unavailable,
        ..report
    };
    let wire = serde_json::to_value(&unavailable).unwrap();
    assert_eq!(wire["scratchUsage"], "unavailable");
    assert_eq!(serde_json::from_value::<TeardownReport>(wire).unwrap(), unavailable);
}

#[test]
fn event_bytes_and_egress_hosts_reject_unbounded_wire_input() {
    let too_many_bytes = vec![0xff; MAX_SESSION_EVENT_BYTES + 1];
    assert!(EventBytes::try_from(too_many_bytes.clone()).is_err());
    let stdout = json!({ "stdout": { "sequence": 1, "bytes": too_many_bytes } });
    assert!(serde_json::from_value::<SessionEvent>(stdout).is_err());
    let host = "x".repeat(MAX_EGRESS_HOST_BYTES + 1);
    assert!(EgressHost::try_from(host.clone()).is_err());
    assert!(EgressHost::try_from("/private/secret".to_owned()).is_err());
    let denied = json!({
        "egressDenied": {
            "sequence": 2,
            "host": host,
            "reason": "hostNotAllowed"
        }
    });
    assert!(serde_json::from_value::<SessionEvent>(denied).is_err());
}

#[test]
fn microvm_wire_types_implement_specta_type() {
    fn exported<T: specta::Type>() {}
    exported::<SessionDescription>();
    exported::<SessionEvent>();
    exported::<TeardownReport>();
    exported::<EventBytes>();
    exported::<EgressHost>();
}
