use crate::daemon_artifact::{
    MAX_VERSION_BYTES, SHA256_HEX_BYTES, valid_sha256_hex, valid_version,
};
use crate::remote_connect::has_forgeable_character;
use crate::remote_consent::RemoteConsentArtifact;
use crate::remote_leases::{MAX_LABEL_BYTES, is_valid_text};
use crate::remote_protocol::ProtocolText;
use crate::text_safety::is_bidi_control;
use shared_errors::RemoteConnectError;

const EXPECTED_BIDI_CONTROLS: usize = 12;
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
            is_bidi_control(*character)
                && has_forgeable_character(&text)
                && !is_valid_text(&text, MAX_LABEL_BYTES)
                && ProtocolText::try_from(text).is_err()
        })
        .count();
    assert_eq!(rejected_controls, EXPECTED_BIDI_CONTROLS);
    assert!(has_forgeable_character("owner\u{1b}"));
    assert!(!has_forgeable_character("owner"));
}
