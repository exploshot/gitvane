use shared_errors::{Error, TeamDocumentRejection};
use team_docs::{DeviceId, DeviceKey};
use workspace_runtime::presence::{PresenceContext, PresenceHub, PresenceState};

const DOCUMENT: &str = "doc-1";

fn device() -> DeviceId {
    DeviceKey::load_or_create_marked(crate::memory_key_vault::memory_vault().as_ref())
        .unwrap()
        .0
        .device_id()
}

fn state() -> PresenceState {
    PresenceState {
        display_name: "ada".to_owned(),
        context: PresenceContext::Programme("p".to_owned()),
    }
}

fn payload_from(device: &DeviceId) -> Vec<u8> {
    let hub = PresenceHub::new(*device);
    hub.set_local(DOCUMENT, state()).unwrap();
    hub.outgoing(DOCUMENT).unwrap().unwrap()
}

#[test]
fn untrusted_sender_is_rejected_and_trusted_sender_is_listed() {
    let local = device();
    let peer = device();
    let stranger = device();
    let hub = PresenceHub::new(local);
    hub.set_local(DOCUMENT, state()).unwrap();
    let trusted = vec![peer.to_hex()];
    let rejected =
        hub.receive(&trusted, DOCUMENT, &stranger, &payload_from(&stranger)).unwrap_err();
    assert!(matches!(
        rejected,
        Error::TeamDocument { reason: TeamDocumentRejection::UntrustedPeer }
    ));
    assert!(hub.members(DOCUMENT).unwrap().is_empty());

    hub.receive(&trusted, DOCUMENT, &peer, &payload_from(&peer)).unwrap();
    let members = hub.members(DOCUMENT).unwrap();
    assert_eq!(members.len(), 1);
    assert_eq!(members[0].device, peer);

    let spoofed = hub.receive(&trusted, DOCUMENT, &peer, &payload_from(&local)).unwrap_err();
    assert!(matches!(
        spoofed,
        Error::TeamDocument { reason: TeamDocumentRejection::UntrustedPeer }
    ));
}
