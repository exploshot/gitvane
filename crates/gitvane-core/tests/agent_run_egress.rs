use agents::microvm::session::SessionGateway;
use gitvane_core::agent_run_egress::ProviderSessionGateway;
use shared_errors::{Error, MicroVmRefusal, MicroVmSessionId, MicroVmStage};
use shared_types::provider::{
    ProviderAccount, ProviderDeployment, ProviderKind, ProviderProfile, ProviderTokenKind,
};
use std::sync::Arc;

const SESSION_ONE: &str = "11111111111111111111111111111111";
const SESSION_TWO: &str = "22222222222222222222222222222222";
const NONCE_BYTES: usize = 32;
const EGRESS_REVISION: u64 = 1;
const SESSION_THREE: &str = "33333333333333333333333333333333";
const API_ORIGIN: &str = "https://api.github.com:443";
const WEB_ORIGIN: &str = "https://github.com:443";
const ACCOUNT_ID: &str = "101";
const PROXY_ORIGIN: &str = "https://proxy.example.test:443";

fn profile(proxy: Option<&str>) -> ProviderProfile {
    ProviderProfile {
        account: ProviderAccount {
            connection_id: format!("github|{API_ORIGIN}|{ACCOUNT_ID}"),
            kind: ProviderKind::GitHub,
            deployment: ProviderDeployment::Cloud,
            account_id: ACCOUNT_ID.to_owned(),
            login: "reviewer".to_owned(),
            api_origin: API_ORIGIN.to_owned(),
            web_origin: WEB_ORIGIN.to_owned(),
            server_version: None,
        },
        token_kind: ProviderTokenKind::PersonalAccess,
        proxy: proxy.map(str::to_owned),
        trusted_root_pem: None,
        oauth: None,
    }
}

#[test]
fn configured_gateway_loads_profiles_for_each_run_launch() {
    let root = tempfile::tempdir().expect("temporary root");
    let store = Arc::new(store::open_app_sql_store(root.path()).expect("store"));
    let gateway = ProviderSessionGateway::configured(Arc::clone(&store));
    let nonce = [7_u8; NONCE_BYTES];
    let first = MicroVmSessionId::try_from(SESSION_ONE.to_owned()).expect("first session");
    gateway.issue(&first, &nonce, EGRESS_REVISION).expect("empty profile launch");
    store::put_provider_profile(&store, &profile(None)).expect("connected profile");
    let loaded = store::list_provider_profiles(&store).expect("listed profiles");
    assert_eq!(loaded.profiles.len(), 1);
    let second = MicroVmSessionId::try_from(SESSION_TWO.to_owned()).expect("second session");
    gateway.issue(&second, &nonce, EGRESS_REVISION).expect("connected profile launch");
    store::put_provider_profile(&store, &profile(Some(PROXY_ORIGIN)))
        .expect("unsupported profile update");
    let third = MicroVmSessionId::try_from(SESSION_THREE.to_owned()).expect("third session");
    assert!(matches!(
        gateway.issue(&third, &nonce, EGRESS_REVISION),
        Err(Error::MicroVmRefused { stage: MicroVmStage::Egress, .. })
    ));
}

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
