use agents::microvm::session::{
    GatewayEgressMethod, GatewayEgressRequest, GatewayEgressVerdict, SessionGateway,
};
use gitvane_core::agent_run_egress::ProviderSessionGateway;
use shared_errors::{Error, MicroVmRefusal, MicroVmSessionId, MicroVmStage};
use shared_types::account_registry::{
    AccountCredentialReference, AccountId, AccountProfile, AccountToolKind,
};
use shared_types::microvm::EgressDenyReason;
use std::sync::Arc;
use store::AccountRegistryMutation;

const SESSION_ONE: &str = "11111111111111111111111111111111";
const SESSION_TWO: &str = "22222222222222222222222222222222";
const NONCE_BYTES: usize = 32;
const EGRESS_REVISION: u64 = 1;
const SESSION_THREE: &str = "33333333333333333333333333333333";
const ACCOUNT_ID: &str = "11111111-1111-1111-1111-111111111111";
const OTHER_ACCOUNT_ID: &str = "22222222-2222-2222-2222-222222222222";
const MODEL_URL: &str = "https://api.anthropic.com/v1/messages";
const TEST_HANDLE: &str = "keychain:egress-test";

fn account(id: &str) -> AccountProfile {
    AccountProfile {
        id: AccountId::try_from(id.to_owned()).expect("account id"),
        tool: AccountToolKind::ClaudeCode,
        label: id.to_owned(),
        credential: AccountCredentialReference::ApiKey { handle: TEST_HANDLE.to_owned() },
        enabled: true,
        concurrency_cap: 1,
        created_at_unix_seconds: 1,
        updated_at_unix_seconds: 1,
    }
}

#[tokio::test]
async fn configured_gateway_denies_global_account_without_session_selection() {
    let root = tempfile::tempdir().expect("temporary root");
    let store = Arc::new(store::open_app_sql_store(root.path()).expect("store"));
    let (_, revision) = store.load_configured_account_registry_revision().expect("registry");
    store
        .mutate_configured_account_registry(
            revision,
            AccountRegistryMutation::Add(account(ACCOUNT_ID)),
        )
        .expect("registered account");
    let gateway = ProviderSessionGateway::configured(Arc::clone(&store));
    let nonce = [7_u8; NONCE_BYTES];
    let first = MicroVmSessionId::try_from(SESSION_ONE.to_owned()).expect("first session");
    let capability = gateway.issue(&first, &nonce, EGRESS_REVISION, None).expect("guest session");
    let outcome = gateway
        .request(
            first,
            nonce,
            EGRESS_REVISION,
            GatewayEgressRequest {
                capability,
                url: MODEL_URL.to_owned(),
                method: GatewayEgressMethod::Post,
                account_id: ACCOUNT_ID.to_owned(),
                body: b"{}".to_vec(),
                headers: Vec::new(),
            },
        )
        .await
        .expect("egress outcome");
    assert!(outcome.decisions.len() >= 1);
    assert!(matches!(
        &outcome.decisions[0].verdict,
        GatewayEgressVerdict::Denied(EgressDenyReason::HostNotAllowed)
    ));
    assert!(outcome.response.is_err());
    let other = AccountId::try_from(OTHER_ACCOUNT_ID.to_owned()).expect("other account");
    let second = MicroVmSessionId::try_from(SESSION_TWO.to_owned()).expect("second session");
    assert!(matches!(
        gateway.issue(&second, &nonce, EGRESS_REVISION, Some(&other)),
        Err(Error::MicroVmRefused { stage: MicroVmStage::Egress, .. })
    ));
    let selected = AccountId::try_from(ACCOUNT_ID.to_owned()).expect("selected account");
    let third = MicroVmSessionId::try_from(SESSION_THREE.to_owned()).expect("third session");
    gateway
        .issue(&third, &nonce, EGRESS_REVISION, Some(&selected))
        .expect("selected account session");
}

#[test]
fn gateway_capability_is_session_nonce_revision_bound_and_revoked() {
    let gateway = ProviderSessionGateway::new();
    let session = MicroVmSessionId::try_from(SESSION_ONE.to_owned()).expect("session");
    let unknown = MicroVmSessionId::try_from(SESSION_TWO.to_owned()).expect("unknown");
    let nonce = [7_u8; NONCE_BYTES];
    let wrong_nonce = [8_u8; NONCE_BYTES];
    let capability = gateway.issue(&session, &nonce, EGRESS_REVISION, None).expect("issue");
    gateway.open(&session, &nonce, EGRESS_REVISION, &capability).expect("open");
    let attempts = [
        gateway.issue(&session, &nonce, EGRESS_REVISION, None),
        gateway.issue(&unknown, &[], EGRESS_REVISION, None),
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
        gateway.issue(&session, &nonce, EGRESS_REVISION, None),
        Err(Error::MicroVmRefused { .. })
    ));
}
