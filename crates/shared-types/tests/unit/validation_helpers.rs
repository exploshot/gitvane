use shared_errors::RemoteConnectError;
use shared_types::daemon_artifact::DaemonArtifactTarget;
use shared_types::remote_connect::RemoteConnectIntent;
use shared_types::remote_consent::RemoteConsentArtifact;
use shared_types::remote_leases::RemoteOccupiedRefusal;
use shared_types::remote_protocol::{ProtocolText, REMOTE_PROTOCOL_VERSION};
use shared_types::text_safety::{is_bidi_control, sanitize_lines};

const EXPECTED_BIDI_CONTROLS: usize = 12;
const MAX_VERSION_BYTES: usize = 128;
const SHA256_HEX_BYTES: usize = 64;

#[test]
fn artifact_fields_share_exact_version_and_digest_rules() {
    let mut consent = RemoteConsentArtifact {
        target: DaemonArtifactTarget::Aarch64UnknownLinuxMusl,
        binary_version: "0.1.0-rc.1+build_2".to_owned(),
        protocol_version: REMOTE_PROTOCOL_VERSION,
        sha256: "a".repeat(SHA256_HEX_BYTES),
        byte_length: 1,
    };
    assert!(consent.validate().is_ok());
    let versions = [String::new(), "bad version".to_owned(), "v".repeat(MAX_VERSION_BYTES + 1)];
    let mut versions_exercised = 0;
    for version in versions {
        consent.binary_version = version;
        assert!(matches!(
            consent.validate(),
            Err(RemoteConnectError::InvalidIntent { field: "artifact.binaryVersion" })
        ));
        versions_exercised += 1;
    }
    assert!(versions_exercised > 0);
    consent.binary_version = "0.1.0".to_owned();
    let digests = ["A".repeat(SHA256_HEX_BYTES), "a".repeat(SHA256_HEX_BYTES - 1)];
    let mut digests_exercised = 0;
    for digest in digests {
        consent.sha256 = digest;
        assert!(matches!(
            consent.validate(),
            Err(RemoteConnectError::InvalidIntent { field: "artifact.sha256" })
        ));
        digests_exercised += 1;
    }
    assert!(digests_exercised > 0);
}

#[test]
fn remote_text_rejects_every_forgeable_character() {
    let controls = ['\u{061c}', '\u{200e}', '\u{200f}']
        .into_iter()
        .chain('\u{202a}'..='\u{202e}')
        .chain('\u{2066}'..='\u{2069}')
        .collect::<Vec<_>>();
    assert_eq!(controls.len(), EXPECTED_BIDI_CONTROLS);
    for character in controls.into_iter().chain(['\u{1b}']) {
        let text = format!("owner{character}");
        if character != '\u{1b}' {
            assert!(is_bidi_control(character));
        }
        assert!(ProtocolText::try_from(text.clone()).is_err());
        let refusal = RemoteOccupiedRefusal {
            worktree: "/repository".to_owned(),
            owner: text.clone(),
            task_id: "task".to_owned(),
        };
        assert!(!refusal.is_bounded());
        assert!(
            RemoteConnectIntent::new(
                "example.test".to_owned(),
                Some("operator".to_owned()),
                22,
                ProtocolText::try_from("repository".to_owned()).unwrap(),
                format!("/{text}"),
            )
            .is_err()
        );
    }
    assert!(ProtocolText::try_from("owner".to_owned()).is_ok());
    assert!(
        RemoteOccupiedRefusal {
            worktree: "/repository".to_owned(),
            owner: "owner".to_owned(),
            task_id: "task".to_owned(),
        }
        .is_bounded()
    );
}

#[test]
fn several_lines_keep_their_breaks_and_show_hidden_characters() {
    assert_eq!(
        sanitize_lines("first\r\n\tsecond\u{1b}[31m\n\nlast\n\n"),
        "first\n\\tsecond\\u{1b}[31m\n\nlast"
    );
}
