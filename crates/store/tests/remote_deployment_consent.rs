use shared_types::daemon_artifact::DaemonArtifactTarget;
use shared_types::remote_consent::{
    RemoteConsentArtifact, RemoteDeploymentConsentRequest, RemoteDeploymentTarget,
};
use store::engine::{REMOTE_DEPLOYMENT_CONSENT, RecordKey};
use store::{
    DurableGrantee, REMOTE_DEPLOYMENT_CONSENT_LIMIT, count_raw_durable_blobs_for_test,
    get_raw_durable_blob_for_test, get_remote_deployment_consent, list_remote_deployment_consent,
    open_app_sql_store, put_raw_durable_blob_for_test, put_remote_deployment_consent,
    record_remote_deployment_consent, remove_remote_deployment_consent,
};

const DIGEST_A: &str = "aa11bb22cc33dd44ee55ff6600778899aabbccddeeff00112233445566778899";
const GUI: &str = "gui";
const DIGEST_B: &str = "bb22cc33dd44ee55ff6600778899aabbccddeeff001122334455667788990011";

fn consent_record_key(consent_key: &str) -> RecordKey {
    RecordKey::new().text(GUI).text(consent_key)
}

fn request(host: &str, digest: &str) -> RemoteDeploymentConsentRequest {
    request_for_target(host, Some("operator"), 2222, digest)
}

fn request_for_target(
    host: &str,
    user: Option<&str>,
    port: u16,
    digest: &str,
) -> RemoteDeploymentConsentRequest {
    RemoteDeploymentConsentRequest::new(
        RemoteDeploymentTarget::new(host.into(), user.map(str::to_owned), port).unwrap(),
        vec![RemoteConsentArtifact {
            target: DaemonArtifactTarget::X86_64UnknownLinuxMusl,
            binary_version: "1.0.0".into(),
            protocol_version: 1,
            sha256: digest.into(),
            byte_length: 1,
        }],
    )
    .unwrap()
}

#[tokio::test]
async fn consent_survives_reopen_and_is_scoped_to_destination_grantee_and_digest() {
    let root = tempfile::tempdir().unwrap();
    let approved = request("approved.example.test", DIGEST_A);
    let first = open_app_sql_store(root.path()).unwrap();
    let recorded =
        record_remote_deployment_consent(&first, DurableGrantee::Gui, &approved).unwrap();
    let cli_recorded =
        record_remote_deployment_consent(&first, DurableGrantee::Cli, &approved).unwrap();
    first.close().await.expect("close first owner");
    let store = open_app_sql_store(root.path()).unwrap();
    assert_eq!(
        get_remote_deployment_consent(&store, DurableGrantee::Gui, &recorded.consent_key())
            .unwrap(),
        Some(recorded.clone())
    );
    assert_eq!(
        get_remote_deployment_consent(&store, DurableGrantee::Cli, &recorded.consent_key())
            .unwrap(),
        Some(cli_recorded.clone())
    );
    assert_eq!(
        list_remote_deployment_consent(&store, DurableGrantee::Gui).unwrap().grants,
        vec![recorded.clone()]
    );
    assert_eq!(
        list_remote_deployment_consent(&store, DurableGrantee::Cli).unwrap().grants,
        vec![cli_recorded.clone()]
    );
    assert!(
        get_remote_deployment_consent(
            &store,
            DurableGrantee::Gui,
            &request("other.example.test", DIGEST_A).consent_key()
        )
        .unwrap()
        .is_none()
    );
    assert!(recorded.authorizes(&approved));
    assert!(!recorded.authorizes(&request("approved.example.test", DIGEST_B)));
    assert!(!recorded.authorizes(&request_for_target(
        "approved.example.test",
        Some("other"),
        2222,
        DIGEST_A
    )));
    assert!(!recorded.authorizes(&request_for_target(
        "approved.example.test",
        Some("operator"),
        2223,
        DIGEST_A
    )));
    assert!(
        remove_remote_deployment_consent(&store, DurableGrantee::Gui, &recorded.consent_key())
            .unwrap()
    );
    assert!(
        !remove_remote_deployment_consent(&store, DurableGrantee::Gui, &recorded.consent_key())
            .unwrap()
    );
    assert!(
        get_remote_deployment_consent(&store, DurableGrantee::Gui, &recorded.consent_key())
            .unwrap()
            .is_none()
    );
    assert_eq!(
        get_remote_deployment_consent(&store, DurableGrantee::Cli, &recorded.consent_key())
            .unwrap(),
        Some(cli_recorded)
    );
}

#[tokio::test]
async fn consent_capacity_allows_updates_but_rejects_new_rows_and_over_cap_reads() {
    let root = tempfile::tempdir().unwrap();
    let store = open_app_sql_store(root.path()).unwrap();
    let mut recorded = Vec::new();
    for index in 0..REMOTE_DEPLOYMENT_CONSENT_LIMIT {
        let request = request(&format!("limit-{index}.example.test"), DIGEST_A);
        recorded
            .push(record_remote_deployment_consent(&store, DurableGrantee::Gui, &request).unwrap());
    }
    assert_eq!(
        list_remote_deployment_consent(&store, DurableGrantee::Gui).unwrap().grants.len() as u64,
        REMOTE_DEPLOYMENT_CONSENT_LIMIT
    );
    put_remote_deployment_consent(&store, DurableGrantee::Gui, &recorded[0]).unwrap();
    assert!(
        record_remote_deployment_consent(
            &store,
            DurableGrantee::Gui,
            &request("overflow.example.test", DIGEST_A)
        )
        .is_err()
    );
    let overflow_key = request("direct-overflow.example.test", DIGEST_A).consent_key();
    put_raw_durable_blob_for_test(
        &store,
        &REMOTE_DEPLOYMENT_CONSENT,
        &consent_record_key(&overflow_key),
        &overflow_key,
        &[255u8],
    )
    .unwrap();
    assert!(list_remote_deployment_consent(&store, DurableGrantee::Gui).is_err());
}

#[tokio::test]
async fn a_valid_consent_filed_under_a_different_key_is_refused() {
    let root = tempfile::tempdir().unwrap();
    let approved = request("approved.example.test", DIGEST_A);
    let first = open_app_sql_store(root.path()).unwrap();
    let recorded =
        record_remote_deployment_consent(&first, DurableGrantee::Gui, &approved).unwrap();
    first.close().await.expect("close first owner");
    let foreign_key = request("misfiled.example.test", DIGEST_A).consent_key();
    let store = open_app_sql_store(root.path()).unwrap();
    let payload = get_raw_durable_blob_for_test(
        &store,
        &REMOTE_DEPLOYMENT_CONSENT,
        &consent_record_key(&recorded.consent_key()),
    )
    .unwrap()
    .unwrap()
    .payload;
    put_raw_durable_blob_for_test(
        &store,
        &REMOTE_DEPLOYMENT_CONSENT,
        &consent_record_key(&foreign_key),
        &foreign_key,
        &payload,
    )
    .unwrap();
    assert!(
        get_remote_deployment_consent(
            &store,
            DurableGrantee::Gui,
            &request("misfiled.example.test", DIGEST_A).consent_key()
        )
        .is_err()
    );
    let listed = list_remote_deployment_consent(&store, DurableGrantee::Gui).unwrap();
    assert_eq!(listed.grants, vec![recorded]);
    assert_eq!(listed.recoveries.len(), 1);
}

#[tokio::test]
async fn corrupt_consent_is_refused_and_list_reports_recovery_without_deleting_row() {
    let root = tempfile::tempdir().unwrap();
    let key = request("corrupt.example.test", DIGEST_A).consent_key();
    let first = open_app_sql_store(root.path()).unwrap();
    first.close().await.expect("close first owner");
    let store = open_app_sql_store(root.path()).unwrap();
    put_raw_durable_blob_for_test(
        &store,
        &REMOTE_DEPLOYMENT_CONSENT,
        &consent_record_key(&key),
        &key,
        &[255u8, 1, 2],
    )
    .unwrap();
    assert!(get_remote_deployment_consent(&store, DurableGrantee::Gui, &key).is_err());
    let listed = list_remote_deployment_consent(&store, DurableGrantee::Gui).unwrap();
    assert!(listed.grants.is_empty());
    assert_eq!(listed.recoveries.len(), 1);
    assert_eq!(count_raw_durable_blobs_for_test(&store, &REMOTE_DEPLOYMENT_CONSENT).unwrap(), 1);
}
