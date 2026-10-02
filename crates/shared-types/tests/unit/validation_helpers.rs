use crate::daemon_artifact::{
    MAX_VERSION_BYTES, SHA256_HEX_BYTES, valid_sha256_hex, valid_version,
};
use crate::remote_connect::{BIDIRECTIONAL_CONTROLS, has_forgeable_character};
use crate::remote_consent::RemoteConsentArtifact;
use crate::remote_leases::{LEASE_ID_LENGTH, MAX_LABEL_BYTES, RemoteLeaseId, is_valid_text};
use crate::remote_protocol::{
    HandshakeNonce, ProtocolText, RemoteCloneJobId, RemoteGrantId, RemoteIncarnationId,
    RemoteSessionId,
};
use crate::remote_workers::{WorkerProfileId, WorkerProfileLabel, WorkerTaskId};
use shared_errors::RemoteConnectError;

const EXPECTED_BIDI_CONTROLS: usize = 12;
const MINIMUM_VALIDATED_STRING_TYPES: usize = 9;

#[test]
fn artifact_fields_share_exact_version_and_digest_rules() {
    assert!(valid_version("0.1.0-rc.1+build_2"));
    assert!(!valid_version(""));
    assert!(!valid_version("bad version"));
    assert!(!valid_version(&"v".repeat(MAX_VERSION_BYTES + 1)));
    assert!(valid_sha256_hex(&"a".repeat(SHA256_HEX_BYTES)));
    assert!(!valid_sha256_hex(&"A".repeat(SHA256_HEX_BYTES)));
    assert!(!valid_sha256_hex(&"a".repeat(SHA256_HEX_BYTES - 1)));
    let mut consent = RemoteConsentArtifact {
        target: crate::daemon_artifact::DaemonArtifactTarget::Aarch64UnknownLinuxMusl,
        binary_version: "0.1.0".to_owned(),
        protocol_version: crate::remote_protocol::REMOTE_PROTOCOL_VERSION,
        sha256: "a".repeat(SHA256_HEX_BYTES),
        byte_length: 1,
    };
    assert!(consent.validate().is_ok());
    consent.binary_version = "bad version".to_owned();
    assert!(matches!(
        consent.validate(),
        Err(RemoteConnectError::InvalidIntent { field: "artifact.binaryVersion" })
    ));
    consent.binary_version = "0.1.0".to_owned();
    consent.sha256 = "A".repeat(SHA256_HEX_BYTES);
    assert!(matches!(
        consent.validate(),
        Err(RemoteConnectError::InvalidIntent { field: "artifact.sha256" })
    ));
}

#[test]
fn remote_text_rejects_every_forgeable_character() {
    let rejected_controls = ['\u{061c}', '\u{200e}', '\u{200f}']
        .into_iter()
        .chain('\u{202a}'..='\u{202e}')
        .chain('\u{2066}'..='\u{2069}')
        .filter(|character| {
            let text = format!("owner{character}");
            BIDIRECTIONAL_CONTROLS.contains(character)
                && has_forgeable_character(&text)
                && !is_valid_text(&text, MAX_LABEL_BYTES)
                && ProtocolText::try_from(text).is_err()
        })
        .count();
    assert_eq!(rejected_controls, EXPECTED_BIDI_CONTROLS);
    assert!(has_forgeable_character("owner\u{1b}"));
    assert!(!has_forgeable_character("owner"));
}

#[test]
fn validated_string_types_retain_predicates_and_wire_roundtrips() {
    let validators: [fn() -> bool; 10] = [
        || {
            RemoteSessionId::try_from("identifier-123456".to_owned()).is_ok()
                && RemoteSessionId::try_from("short".to_owned()).is_err()
        },
        || {
            RemoteIncarnationId::try_from("identifier-123456".to_owned()).is_ok()
                && RemoteIncarnationId::try_from("short".to_owned()).is_err()
        },
        || {
            RemoteGrantId::try_from("identifier-123456".to_owned()).is_ok()
                && RemoteGrantId::try_from("short".to_owned()).is_err()
        },
        || {
            HandshakeNonce::try_from("identifier-123456".to_owned()).is_ok()
                && HandshakeNonce::try_from("short".to_owned()).is_err()
        },
        || {
            RemoteCloneJobId::try_from("identifier-123456".to_owned()).is_ok()
                && RemoteCloneJobId::try_from("short".to_owned()).is_err()
        },
        || {
            RemoteLeaseId::try_from("a".repeat(LEASE_ID_LENGTH)).is_ok()
                && RemoteLeaseId::try_from("A".repeat(LEASE_ID_LENGTH)).is_err()
        },
        || {
            WorkerProfileId::try_from("profile-1".to_owned()).is_ok()
                && WorkerProfileId::try_from("-profile".to_owned()).is_err()
        },
        || {
            WorkerTaskId::try_from("task 1".to_owned()).is_ok()
                && WorkerTaskId::try_from("task\u{061c}".to_owned()).is_err()
        },
        || {
            WorkerProfileLabel::try_from("profile 1".to_owned()).is_ok()
                && WorkerProfileLabel::try_from("profile\u{200e}".to_owned()).is_err()
        },
        || {
            ProtocolText::try_from("status".to_owned()).is_ok()
                && ProtocolText::try_from("status\u{200f}".to_owned()).is_err()
        },
    ];
    let passing_validators = validators.iter().filter(|validate| validate()).count();
    assert!(passing_validators >= MINIMUM_VALIDATED_STRING_TYPES);
    assert_eq!(passing_validators, validators.len());
    let session = RemoteSessionId::try_from("identifier-123456".to_owned()).unwrap();
    let wire = serde_json::to_string(&session).unwrap();
    assert_eq!(serde_json::from_str::<RemoteSessionId>(&wire).unwrap(), session);
    assert_eq!(
        RemoteLeaseId::try_from("a".repeat(LEASE_ID_LENGTH)).unwrap().as_str(),
        "a".repeat(LEASE_ID_LENGTH)
    );
}
