use super::support::ScriptedTransport;

use git_engine::{
    GitEnvironmentPolicy, LfsEndpointSource, LfsObject, lfs_endpoint_source, lfs_object_to_download,
};
use providers::lfs::{LfsEndpoint, LfsTrust, Reach, fetch_object, request_download};
use providers::transport::HttpResponse;
use reqwest::StatusCode;
use reqwest::header::HeaderMap;
use serde_json::json;
use shared_errors::{Error, LfsDownloadRefusal};
use shared_types::LfsPreviewUse;

const OBJECT_OID: &str = "a3e12079def554725c134130d7895d953d65d1781888af7fc3ea3f45b4b2cf47";
const OBJECT_SIZE: u64 = 11;

struct NoopProgress;

impl providers::lfs::LfsProgress for NoopProgress {
    fn received(&self, _bytes: u64) {}

    fn cancelled(&self) -> bool {
        false
    }
}

fn pointer_text(oid: &str, size: u64) -> String {
    format!("version https://git-lfs.github.com/spec/v1\noid sha256:{oid}\nsize {size}\n")
}

fn fixture(remote_url: &str) -> (LfsEndpointSource, LfsObject) {
    test_support::isolate_ambient_git_config();
    let (_directory, repo) = test_support::repository();
    repo.remote("origin", remote_url).unwrap();
    let blob_oid = repo.blob(pointer_text(OBJECT_OID, OBJECT_SIZE).as_bytes()).unwrap();
    let repo_path = repo.workdir().unwrap().to_str().unwrap().to_owned();
    let object =
        lfs_object_to_download(&repo_path, &blob_oid.to_string(), Some(LfsPreviewUse::Image))
            .unwrap();
    let source =
        lfs_endpoint_source(&repo_path, "origin", GitEnvironmentPolicy::ScrubInherited, None)
            .unwrap();
    (source, object)
}

fn batch_response(
    body: serde_json::Value,
) -> Result<HttpResponse, providers::transport::TransportFault> {
    Ok(HttpResponse {
        status: StatusCode::OK,
        headers: HeaderMap::new(),
        body: serde_json::to_vec(&body).unwrap(),
    })
}

#[tokio::test]
async fn the_batch_request_goes_to_the_endpoint_objects_batch_path() {
    let (source, object) = fixture("https://forge.example.test/owner/name.git");
    let endpoint = LfsEndpoint::new(&source, None).unwrap();
    let transport = ScriptedTransport::new(vec![batch_response(json!({
        "transfer": "basic",
        "objects": [{
            "oid": OBJECT_OID,
            "size": OBJECT_SIZE,
            "actions": {"download": {"href": "https://forge.example.test/storage/obj"}},
        }],
    }))]);
    request_download(transport.as_ref(), &endpoint, None, &object).await.unwrap();
    assert_eq!(
        transport.urls(),
        vec!["https://forge.example.test/owner/name.git/info/lfs/objects/batch".to_owned()]
    );
}

#[tokio::test]
async fn an_answer_naming_a_different_object_is_refused() {
    let (source, object) = fixture("https://forge.example.test/owner/name.git");
    let endpoint = LfsEndpoint::new(&source, None).unwrap();
    let transport = ScriptedTransport::new(vec![batch_response(json!({
        "objects": [{
            "oid": "f".repeat(64),
            "size": OBJECT_SIZE,
            "actions": {"download": {"href": "https://forge.example.test/storage/obj"}},
        }],
    }))]);
    let error = request_download(transport.as_ref(), &endpoint, None, &object)
        .await
        .err()
        .expect("the download is refused");
    assert!(matches!(error, Error::LfsDownload { reason: LfsDownloadRefusal::AnswerInvalid, .. }));
}

#[tokio::test]
async fn a_not_found_error_code_is_reported_as_not_on_server() {
    let (source, object) = fixture("https://forge.example.test/owner/name.git");
    let endpoint = LfsEndpoint::new(&source, None).unwrap();
    let transport = ScriptedTransport::new(vec![batch_response(json!({
        "objects": [{
            "oid": OBJECT_OID,
            "size": OBJECT_SIZE,
            "error": {"code": 404, "message": "not found"},
        }],
    }))]);
    let error = request_download(transport.as_ref(), &endpoint, None, &object)
        .await
        .err()
        .expect("the download is refused");
    assert!(matches!(error, Error::LfsDownload { reason: LfsDownloadRefusal::NotOnServer, .. }));
}

#[tokio::test]
async fn a_disallowed_storage_header_is_refused() {
    let (source, object) = fixture("https://forge.example.test/owner/name.git");
    let endpoint = LfsEndpoint::new(&source, None).unwrap();
    let transport = ScriptedTransport::new(vec![batch_response(json!({
        "objects": [{
            "oid": OBJECT_OID,
            "size": OBJECT_SIZE,
            "actions": {"download": {
                "href": "https://forge.example.test/storage/obj",
                "header": {"X-Evil-Header": "value"},
            }},
        }],
    }))]);
    let error = request_download(transport.as_ref(), &endpoint, None, &object)
        .await
        .err()
        .expect("the download is refused");
    assert!(matches!(
        error,
        Error::LfsDownload { reason: LfsDownloadRefusal::StorageHeadersRefused, .. }
    ));
}

#[tokio::test]
async fn our_authorization_echoed_back_on_another_origin_is_refused() {
    let (source, object) = fixture("https://forge.example.test/owner/name.git");
    let endpoint = LfsEndpoint::new(&source, None).unwrap();
    let credential = git_engine::GitCredential::UserPassPlaintext {
        username: "ada".to_owned(),
        secret: git_engine::SecretBytes::from(b"token".to_vec()),
    };
    let sent = credential.basic_authorization().unwrap();
    let sent_value = String::from_utf8(sent.as_ascii().to_vec()).unwrap();
    let transport = ScriptedTransport::new(vec![batch_response(json!({
        "objects": [{
            "oid": OBJECT_OID,
            "size": OBJECT_SIZE,
            "actions": {"download": {
                "href": "https://storage.example.test/obj",
                "header": {"Authorization": sent_value},
            }},
        }],
    }))]);
    let error = request_download(transport.as_ref(), &endpoint, Some(&credential), &object)
        .await
        .err()
        .expect("the download is refused");
    assert!(matches!(
        error,
        Error::LfsDownload { reason: LfsDownloadRefusal::StorageHeadersRefused, .. }
    ));
}

#[tokio::test]
async fn a_storage_href_on_a_forbidden_address_is_refused_before_connecting() {
    let (source, object) = fixture("https://forge.example.test/owner/name.git");
    let endpoint = LfsEndpoint::new(&source, None).unwrap();
    let transport = ScriptedTransport::new(vec![batch_response(json!({
        "objects": [{
            "oid": OBJECT_OID,
            "size": OBJECT_SIZE,
            "actions": {"download": {"href": "https://127.0.0.1:9/obj"}},
        }],
    }))]);
    let action = request_download(transport.as_ref(), &endpoint, None, &object).await.unwrap();
    let error = fetch_object(&action, &endpoint, &LfsTrust::none(), &object, &NoopProgress)
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        Error::LfsDownload { reason: LfsDownloadRefusal::StorageAddressRefused, .. }
    ));
}

#[test]
fn the_users_own_endpoint_and_same_origin_storage_allow_all_addresses() {
    let (source, _) = fixture("https://forge.example.test/owner/name.git");
    let endpoint = LfsEndpoint::new(&source, None).unwrap();
    let addresses = [
        "100.101.1.2:443".parse().unwrap(),
        "127.0.0.1:443".parse().unwrap(),
        "169.254.1.1:443".parse().unwrap(),
        "[::1]:443".parse().unwrap(),
        "[fe80::1]:443".parse().unwrap(),
    ];
    endpoint
        .validate_storage_addresses(&reqwest::Url::parse(source.url()).unwrap(), &addresses)
        .unwrap();
    endpoint
        .validate_storage_addresses(
            &reqwest::Url::parse("https://forge.example.test/storage/object").unwrap(),
            &addresses,
        )
        .unwrap();
}

#[test]
fn carrier_grade_nat_is_refused_for_other_storage_origins() {
    let (source, _) = fixture("https://forge.example.test/owner/name.git");
    let endpoint = LfsEndpoint::new(&source, Some("storage.example.test")).unwrap();
    for href in [
        "https://storage.example.test/object",
        "https://forge.example.test:8443/object",
        "http://forge.example.test/object",
    ] {
        let error = endpoint
            .validate_storage_addresses(
                &reqwest::Url::parse(href).unwrap(),
                &["100.101.1.2:443".parse().unwrap()],
            )
            .unwrap_err();
        assert!(matches!(
            error,
            Error::LfsDownload { reason: LfsDownloadRefusal::StorageAddressRefused, .. }
        ));
    }
}

fn foreign_fixture() -> (LfsEndpointSource, LfsObject) {
    test_support::isolate_ambient_git_config();
    let (_directory, repo) = test_support::repository();
    repo.remote("origin", "https://forge.example.test/owner/name.git").unwrap();
    test_support::commit_file_at(
        &repo,
        ".lfsconfig",
        "[lfs]\nurl = https://files.example.test/lfs\n",
    );
    let blob_oid = repo.blob(pointer_text(OBJECT_OID, OBJECT_SIZE).as_bytes()).unwrap();
    let repo_path = repo.workdir().unwrap().to_str().unwrap();
    let object =
        lfs_object_to_download(repo_path, &blob_oid.to_string(), Some(LfsPreviewUse::Image))
            .unwrap();
    let source = lfs_endpoint_source(
        repo_path,
        "origin",
        GitEnvironmentPolicy::ScrubInherited,
        Some("files.example.test"),
    )
    .unwrap();
    assert!(source.is_foreign());
    (source, object)
}

#[test]
fn a_foreign_endpoint_on_carrier_grade_nat_is_refused() {
    let (source, _) = foreign_fixture();
    let endpoint = LfsEndpoint::new(&source, None).unwrap();
    let error = endpoint
        .validate_storage_addresses(
            &reqwest::Url::parse(source.url()).unwrap(),
            &["100.101.1.2:443".parse().unwrap()],
        )
        .unwrap_err();
    assert!(matches!(
        error,
        Error::LfsDownload { reason: LfsDownloadRefusal::StorageAddressRefused, .. }
    ));
}

fn download_reply(
    href: &str,
    headers: serde_json::Value,
) -> Result<HttpResponse, providers::transport::TransportFault> {
    batch_response(json!({"objects": [{"oid": OBJECT_OID, "size": OBJECT_SIZE,
        "actions": {"download": {"href": href, "header": headers}}}]}))
}

#[tokio::test]
async fn an_accepted_foreign_server_receives_no_authorization_even_if_supplied() {
    let (source, object) = foreign_fixture();
    let endpoint = LfsEndpoint::new(&source, None).unwrap();
    let credential = git_engine::GitCredential::UserPassPlaintext {
        username: "ada".to_owned(),
        secret: git_engine::SecretBytes::from(b"token".to_vec()),
    };
    let transport = ScriptedTransport::new(vec![download_reply(
        "https://storage.example.test/object",
        json!({}),
    )]);
    request_download(transport.as_ref(), &endpoint, Some(&credential), &object).await.unwrap();
    transport.assert_exhausted(1);
    assert_eq!(transport.header(0, "authorization"), None);
}

#[tokio::test]
async fn a_foreign_server_cannot_forward_an_authorization_header_to_storage() {
    let (source, object) = foreign_fixture();
    let endpoint = LfsEndpoint::new(&source, None).unwrap();
    let transport = ScriptedTransport::new(vec![download_reply(
        "https://storage.example.test/object",
        json!({"Authorization": "Bearer token"}),
    )]);
    let error = request_download(transport.as_ref(), &endpoint, None, &object).await.err().unwrap();
    transport.assert_exhausted(1);
    assert!(matches!(
        error,
        Error::LfsDownload { reason: LfsDownloadRefusal::StorageHeadersRefused, .. }
    ));
}

#[test]
fn private_storage_consent_applies_only_to_the_fresh_host() {
    let (source, _) = fixture("https://forge.example.test/owner/name.git");
    let href = reqwest::Url::parse("https://storage.example.test/object").unwrap();
    let private = ["10.20.30.40:443".parse().unwrap()];
    for accepted in [None, Some("old.example.test")] {
        let endpoint = LfsEndpoint::new(&source, accepted).unwrap();
        let error = endpoint.validate_storage_addresses(&href, &private).unwrap_err();
        assert!(
            matches!(error, Error::LfsDownload { host: Some(host), reason: LfsDownloadRefusal::StorageNeedsConsent } if host == "storage.example.test")
        );
    }
    let endpoint = LfsEndpoint::new(&source, Some("storage.example.test")).unwrap();
    endpoint.validate_storage_addresses(&href, &private).unwrap();
    let changed = reqwest::Url::parse("https://changed.example.test/object").unwrap();
    let error = endpoint.validate_storage_addresses(&changed, &private).unwrap_err();
    assert!(
        matches!(error, Error::LfsDownload { host: Some(host), reason: LfsDownloadRefusal::StorageNeedsConsent } if host == "changed.example.test")
    );
}

#[test]
fn acceptance_never_allows_loopback_link_local_metadata_multicast_or_unspecified() {
    let (source, _) = fixture("https://forge.example.test/owner/name.git");
    let href = reqwest::Url::parse("https://storage.example.test/object").unwrap();
    let endpoint = LfsEndpoint::new(&source, Some("storage.example.test")).unwrap();
    let cases = [
        "127.0.0.1:443",
        "169.254.169.254:443",
        "169.254.1.1:443",
        "224.0.0.1:443",
        "0.0.0.0:443",
        "[::1]:443",
        "[fe80::1]:443",
        "[ff02::1]:443",
        "[::]:443",
        "[::ffff:169.254.169.254]:443",
    ];
    let mut checked = 0;
    for address in cases {
        let addresses = [address.parse().unwrap()];
        let error = endpoint.validate_storage_addresses(&href, &addresses).unwrap_err();
        assert!(matches!(
            error,
            Error::LfsDownload { reason: LfsDownloadRefusal::StorageAddressRefused, .. }
        ));
        checked += 1;
    }
    assert!(checked > 0);
}

#[test]
fn a_foreign_server_cannot_get_private_storage_permission_even_for_its_own_host() {
    let (source, _) = foreign_fixture();
    let endpoint = LfsEndpoint::new(&source, Some("storage.example.test")).unwrap();
    for host in ["storage.example.test", "files.example.test"] {
        let href = reqwest::Url::parse(&format!("https://{host}/object")).unwrap();
        let error = endpoint
            .validate_storage_addresses(&href, &["10.20.30.40:443".parse().unwrap()])
            .unwrap_err();
        assert!(matches!(
            error,
            Error::LfsDownload { reason: LfsDownloadRefusal::StorageAddressRefused, .. }
        ));
        endpoint.validate_storage_addresses(&href, &["8.8.8.8:443".parse().unwrap()]).unwrap();
    }
}

#[tokio::test]
async fn accepting_a_storage_host_does_not_allow_authorization_to_reach_it() {
    let (source, object) = fixture("https://forge.example.test/owner/name.git");
    let endpoint = LfsEndpoint::new(&source, Some("storage.example.test")).unwrap();
    let transport = ScriptedTransport::new(vec![download_reply(
        "https://storage.example.test/object",
        json!({"Authorization": "Bearer token"}),
    )]);
    let error = request_download(transport.as_ref(), &endpoint, None, &object).await.err().unwrap();
    transport.assert_exhausted(1);
    assert!(matches!(
        error,
        Error::LfsDownload { reason: LfsDownloadRefusal::StorageHeadersRefused, .. }
    ));
}

#[tokio::test]
async fn only_a_confirmed_remote_workspace_address_receives_a_credential() {
    let (local_source, object) = fixture("https://forge.example.test/owner/name.git");
    let source = LfsEndpointSource::from_remote_workspace(local_source.url()).unwrap();
    let host = source.remote().host();
    assert!(source.is_foreign());
    let endpoint = LfsEndpoint::new(&source, Some(host)).unwrap();
    let credential = git_engine::GitCredential::UserPassPlaintext {
        username: "ada".to_owned(),
        secret: git_engine::SecretBytes::from(b"must-not-leak".to_vec()),
    };
    let reply = || {
        ScriptedTransport::new(vec![batch_response(json!({
            "objects": [{ "oid": OBJECT_OID, "size": OBJECT_SIZE,
                "actions": {"download": {"href": "https://forge.example.test/storage/obj"}}
            }]
        }))])
    };
    let transport = reply();
    request_download(transport.as_ref(), &endpoint, Some(&credential), &object).await.unwrap();
    transport.assert_exhausted(1);
    assert_eq!(transport.header(0, "authorization"), None);
    assert!(matches!(
        endpoint.validate_storage_addresses(
            &reqwest::Url::parse(source.url()).unwrap(),
            &["127.0.0.1:443".parse().unwrap()],
        ),
        Err(Error::LfsDownload { reason: LfsDownloadRefusal::StorageAddressRefused, .. })
    ));
    let address = reqwest::Url::parse(source.url()).unwrap();
    let inside = ["127.0.0.1:443".parse().unwrap()];
    let mut checked = 0;
    for (reach, may_sign_in) in [
        (Reach::Outside, true),
        (Reach::Inside, true),
        (Reach::Outside, false),
        (Reach::Inside, false),
    ] {
        let confirmed = LfsEndpoint::new(&source, None).unwrap().confirmed(reach, may_sign_in);
        let transport = reply();
        request_download(transport.as_ref(), &confirmed, Some(&credential), &object).await.unwrap();
        assert_eq!(transport.header(0, "authorization").is_some(), may_sign_in);
        let is_open = confirmed.validate_storage_addresses(&address, &inside).is_ok();
        assert_eq!(is_open, reach == Reach::Inside);
        checked += 1;
    }
    assert_eq!(checked, 4);
}
