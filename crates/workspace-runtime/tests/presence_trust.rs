use git_engine::validated_team_document_identifier;
use shared_errors::{Error, TeamDocumentRejection};
use store::open_peer_sql_store;
use team_docs::{DeviceId, DeviceKey};
use workspace_runtime::multiplan_actions::create;
use workspace_runtime::presence::{
    PresenceContext, PresenceHub, PresenceState, programme_document,
};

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

#[test]
fn programme_document_identifier_fits_a_real_multiplan_id() {
    let directory = tempfile::tempdir().expect("programme document data directory");
    let store = open_peer_sql_store(directory.path()).expect("programme document store");
    let analysis = create(&store, "Release".to_owned(), 1).expect("create multiplan");
    let document = programme_document(&analysis.snapshot.multiplan.id);
    validated_team_document_identifier(&document).expect("programme document identifier");
}
