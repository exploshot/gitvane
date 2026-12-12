use shared_errors::{Error, TeamDocumentRejection};
use team_docs::DeviceId;
use workspace_runtime::presence::{PresenceContext, PresenceHub, PresenceState};

const DOCUMENT: &str = "doc-1";
const LOCAL: [u8; 32] = [1; 32];
const TRUSTED: [u8; 32] = [2; 32];
const STRANGER: [u8; 32] = [3; 32];

fn state() -> PresenceState {
    PresenceState {
        display_name: "ada".to_owned(),
        context: PresenceContext::Programme("p".to_owned()),
    }
}

fn payload_from(device: [u8; 32]) -> Vec<u8> {
    let hub = PresenceHub::new(DeviceId::from_bytes(device));
    hub.set_local(DOCUMENT, state()).unwrap();
    hub.outgoing(DOCUMENT).unwrap().unwrap()
}

#[test]
fn untrusted_sender_is_rejected_and_trusted_sender_is_listed() {
    let hub = PresenceHub::new(DeviceId::from_bytes(LOCAL));
    hub.set_local(DOCUMENT, state()).unwrap();
    let trusted = vec![DeviceId::from_bytes(TRUSTED).to_hex()];
    let stranger = DeviceId::from_bytes(STRANGER);
    let rejected = hub.receive(&trusted, DOCUMENT, &stranger, &payload_from(STRANGER)).unwrap_err();
    assert!(matches!(
        rejected,
        Error::TeamDocument { reason: TeamDocumentRejection::UntrustedPeer }
    ));
    assert!(hub.members(DOCUMENT).unwrap().is_empty());

    let peer = DeviceId::from_bytes(TRUSTED);
    hub.receive(&trusted, DOCUMENT, &peer, &payload_from(TRUSTED)).unwrap();
    let members = hub.members(DOCUMENT).unwrap();
    assert_eq!(members.len(), 1);
    assert_eq!(members[0].device, peer);

    let spoofed = hub.receive(&trusted, DOCUMENT, &peer, &payload_from(LOCAL)).unwrap_err();
    assert!(matches!(
        spoofed,
        Error::TeamDocument { reason: TeamDocumentRejection::UntrustedPeer }
    ));
}
