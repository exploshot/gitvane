use super::support::ScriptedTransport;

use git_engine::{
    GitEnvironmentPolicy, LfsEndpointSource, LfsObject, lfs_endpoint_source, lfs_object_to_download,
};
use providers::lfs::{LfsEndpoint, LfsTrust, fetch_object, request_download};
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
        lfs_object_to_download(&repo_path, &blob_oid.to_string(), LfsPreviewUse::Image).unwrap();
    let source =
        lfs_endpoint_source(&repo_path, "origin", GitEnvironmentPolicy::ScrubInherited).unwrap();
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
    let endpoint = LfsEndpoint::new(&source).unwrap();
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
    let endpoint = LfsEndpoint::new(&source).unwrap();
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
    let endpoint = LfsEndpoint::new(&source).unwrap();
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
    let endpoint = LfsEndpoint::new(&source).unwrap();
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
    let endpoint = LfsEndpoint::new(&source).unwrap();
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
    let endpoint = LfsEndpoint::new(&source).unwrap();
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

#[tokio::test]
async fn a_storage_href_on_the_endpoints_own_loopback_host_skips_the_address_check() {
    let (source, object) = fixture("https://127.0.0.1:1/owner/name.git");
    let endpoint = LfsEndpoint::new(&source).unwrap();
    let transport = ScriptedTransport::new(vec![batch_response(json!({
        "objects": [{
            "oid": OBJECT_OID,
            "size": OBJECT_SIZE,
            "actions": {"download": {"href": "https://127.0.0.1:1/obj"}},
        }],
    }))]);
    let action = request_download(transport.as_ref(), &endpoint, None, &object).await.unwrap();
    let error = fetch_object(&action, &endpoint, &LfsTrust::none(), &object, &NoopProgress)
        .await
        .unwrap_err();
    assert!(matches!(error, Error::LfsDownload { reason: LfsDownloadRefusal::Unreachable, .. }));
}
