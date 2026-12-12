use std::cell::RefCell;

use shared_errors::{Error, Result, TeamDocumentRejection};
use team_docs::{DeviceId, DeviceKey, KeyVault};
use workspace_runtime::presence::{PresenceContext, PresenceHub, PresenceState};

const DOCUMENT: &str = "doc-1";

#[derive(Default)]
struct MemoryVault(RefCell<Option<Vec<u8>>>);

impl KeyVault for MemoryVault {
    fn read(&self) -> Result<Option<Vec<u8>>> {
        Ok(self.0.borrow().clone())
    }

    fn write(&self, secret: &[u8]) -> Result<()> {
        *self.0.borrow_mut() = Some(secret.to_vec());
        Ok(())
    }
}

fn device() -> DeviceId {
    DeviceKey::load_or_create_marked(&MemoryVault::default()).unwrap().0.device_id()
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
