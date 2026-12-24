use companion_client::PairedHost;
use companion_client_ffi::{CompanionError, ComputerAddress};

const PINNED: &str = "https://relay.own.example/";
const LEARNED: &str = "https://relay.public.example/";

fn address(own_relay: Option<&str>) -> ComputerAddress {
    ComputerAddress {
        node: "node".to_owned(),
        relay: Some(LEARNED.to_owned()),
        addresses: vec!["192.168.1.2:4000".to_owned()],
        own_relay: own_relay.map(str::to_owned),
    }
}

#[test]
fn an_own_relay_arrives_pinned() -> Result<(), CompanionError> {
    let host = PairedHost::try_from(address(Some(PINNED)))?;
    assert_eq!(host.relay.as_deref(), Some(PINNED));
    assert!(host.relay_pinned);
    let host = PairedHost::try_from(address(None))?;
    assert_eq!(host.relay.as_deref(), Some(LEARNED));
    assert!(!host.relay_pinned);
    Ok(())
}
