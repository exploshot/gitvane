use agents::microvm::session::SessionGateway;
use gitvane_core::agent_run_egress::ProviderSessionGateway;
use shared_errors::{Error, MicroVmRefusal, MicroVmSessionId, MicroVmStage};

const SESSION_ONE: &str = "11111111111111111111111111111111";
const SESSION_TWO: &str = "22222222222222222222222222222222";
const NONCE_BYTES: usize = 32;
const EGRESS_REVISION: u64 = 1;

#[test]
fn gateway_capability_is_session_nonce_revision_bound_and_revoked() {
    let gateway = ProviderSessionGateway::new();
    let session = MicroVmSessionId::try_from(SESSION_ONE.to_owned()).expect("session");
    let unknown = MicroVmSessionId::try_from(SESSION_TWO.to_owned()).expect("unknown");
    let nonce = [7_u8; NONCE_BYTES];
    let wrong_nonce = [8_u8; NONCE_BYTES];
    let capability = gateway.issue(&session, &nonce, EGRESS_REVISION).expect("issue");
    gateway.open(&session, &nonce, EGRESS_REVISION, &capability).expect("open");
    let attempts = [
        gateway.issue(&session, &nonce, EGRESS_REVISION),
        gateway.issue(&unknown, &[], EGRESS_REVISION),
        gateway.open(&unknown, &nonce, EGRESS_REVISION, &capability).map(|_| Vec::new()),
        gateway.open(&session, &wrong_nonce, EGRESS_REVISION, &capability).map(|_| Vec::new()),
        gateway.open(&session, &nonce, EGRESS_REVISION + 1, &capability).map(|_| Vec::new()),
        gateway.revoke(&unknown).map(|_| Vec::new()),
    ];
    assert!(!attempts.is_empty());
    assert_eq!(attempts.len(), 6);
    for result in attempts {
        assert!(matches!(
            result,
            Err(Error::MicroVmRefused {
                stage: MicroVmStage::Egress,
                reason: MicroVmRefusal::EgressDenied
            })
        ));
    }
    gateway.revoke(&session).expect("revoke");
    assert!(matches!(
        gateway.open(&session, &nonce, EGRESS_REVISION, &capability),
        Err(Error::MicroVmRefused { .. })
    ));
    assert!(matches!(
        gateway.issue(&session, &nonce, EGRESS_REVISION),
        Err(Error::MicroVmRefused { .. })
    ));
}
