use futures_util::future::BoxFuture;
use iroh::endpoint::{Connection, ConnectionError, RecvStream, VarInt, presets::Minimal};
use iroh::{Endpoint, EndpointAddr, EndpointId, RelayMode};
use providers::companion_iroh::{
    COMPANION_ALPN, CompanionAdmission, CompanionService, MAX_COMPANION_REQUEST_BYTES,
};
use providers::team_document_iroh::TeamDocumentEndpoint;
use shared_errors::Result;
use shared_types::companion::{COMPANION_CLOSE_REFUSED, CompanionReply, CompanionRequest};
use std::collections::BTreeSet;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use team_docs::{DeviceId, DeviceKey, KeyVault};
use tokio::sync::mpsc;

const CLOSE_WAIT: Duration = Duration::from_secs(10);
const SECRET: &str = "secret";
const OVERSIZED: &str = "oversized";
const OVERSIZED_BYTES: usize = 600 * 1024;

struct MemoryVault(Mutex<Option<Vec<u8>>>);

impl KeyVault for MemoryVault {
    fn read(&self) -> Result<Option<Vec<u8>>> {
        Ok(self.0.lock().unwrap().clone())
    }

    fn write(&self, secret: &[u8]) -> Result<()> {
        *self.0.lock().unwrap() = Some(secret.to_vec());
        Ok(())
    }
}

struct Phones {
    paired: Mutex<BTreeSet<String>>,
    offered: Mutex<bool>,
}

impl CompanionService for Phones {
    fn admission(&self, device: &DeviceId) -> Result<CompanionAdmission> {
        if self.paired.lock().unwrap().contains(&device.to_hex()) {
            return Ok(CompanionAdmission::Paired);
        }
        Ok(match *self.offered.lock().unwrap() {
            true => CompanionAdmission::Pairing,
            false => CompanionAdmission::Refused,
        })
    }

    fn answer(
        &self,
        device: DeviceId,
        request: CompanionRequest,
        replies: mpsc::Sender<CompanionReply>,
    ) -> BoxFuture<'_, Result<()>> {
        Box::pin(async move {
            if matches!(&request, CompanionRequest::Pair { secret, .. } if secret == SECRET) {
                self.paired.lock().unwrap().insert(device.to_hex());
            }
            if matches!(&request, CompanionRequest::Status { repository } if repository == OVERSIZED)
            {
                let text = "x".repeat(OVERSIZED_BYTES);
                replies.send(CompanionReply::Output { text }).await.unwrap();
                return Ok(());
            }
            replies.send(CompanionReply::Accepted).await.unwrap();
            if request == CompanionRequest::Approvals {
                std::future::pending::<()>().await;
            }
            Ok(())
        })
    }
}

async fn serve(offered: bool) -> (Arc<Phones>, EndpointAddr) {
    let key = DeviceKey::load_or_create_marked(&MemoryVault(Mutex::new(None))).unwrap().0;
    let endpoint = TeamDocumentEndpoint::bind(&key, None).await.unwrap();
    let port = endpoint.bound_sockets().first().unwrap().port();
    let node = endpoint.id().parse::<EndpointId>().unwrap();
    let phones = Arc::new(Phones { paired: Mutex::default(), offered: Mutex::new(offered) });
    let service: Arc<dyn CompanionService> = Arc::<Phones>::clone(&phones);
    tokio::spawn(async move { endpoint.serve_companions(service).await });
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    (phones, EndpointAddr::new(node).with_ip_addr(address))
}

async fn phone() -> Endpoint {
    Endpoint::builder(Minimal).relay_mode(RelayMode::Disabled).bind().await.unwrap()
}

async fn ask(connection: &Connection, request: &CompanionRequest) -> RecvStream {
    let body = serde_json::to_vec(request).unwrap();
    let (mut send, recv) = connection.open_bi().await.unwrap();
    send.write_all(&u32::try_from(body.len()).unwrap().to_be_bytes()).await.unwrap();
    send.write_all(&body).await.unwrap();
    send.finish().unwrap();
    recv
}

async fn reply(recv: &mut RecvStream) -> CompanionReply {
    let mut length = [0; 4];
    recv.read_exact(&mut length).await.unwrap();
    let mut body = vec![0; u32::from_be_bytes(length) as usize];
    recv.read_exact(&mut body).await.unwrap();
    serde_json::from_slice(&body).unwrap()
}

async fn refused(connection: &Connection) {
    match tokio::time::timeout(CLOSE_WAIT, connection.closed()).await.unwrap() {
        ConnectionError::ApplicationClosed(close) => {
            assert_eq!(close.error_code, VarInt::from_u32(COMPANION_CLOSE_REFUSED));
        }
        other => panic!("the session was not refused: {other}"),
    }
}

fn pair(secret: &str) -> CompanionRequest {
    CompanionRequest::Pair { secret: secret.to_owned(), name: "Phone".to_owned() }
}

#[tokio::test]
async fn a_reply_over_the_limit_is_answered_as_refused() {
    let (phones, address) = serve(false).await;
    let endpoint = phone().await;
    let id = DeviceId::from_bytes(*endpoint.id().as_bytes());
    phones.paired.lock().unwrap().insert(id.to_hex());
    let connection = endpoint.connect(address, COMPANION_ALPN).await.unwrap();

    let request = CompanionRequest::Status { repository: OVERSIZED.to_owned() };
    let mut answer = ask(&connection, &request).await;
    assert!(matches!(reply(&mut answer).await, CompanionReply::Refused { .. }));
}

#[tokio::test]
async fn an_unpaired_phone_is_disconnected_without_an_offer_and_after_a_wrong_secret() {
    let (_phones, address) = serve(false).await;
    refused(&phone().await.connect(address, COMPANION_ALPN).await.unwrap()).await;

    let (phones, address) = serve(true).await;
    let client = phone().await;
    let connection = client.connect(address, COMPANION_ALPN).await.unwrap();
    assert_eq!(reply(&mut ask(&connection, &pair("wrong")).await).await, CompanionReply::Accepted);
    refused(&connection).await;
    assert!(phones.paired.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_paired_phone_is_cut_off_mid_stream_once_it_is_revoked_and_cannot_send_large_frames() {
    let (phones, address) = serve(true).await;
    let client = phone().await;
    let connection = client.connect(address, COMPANION_ALPN).await.unwrap();
    assert_eq!(reply(&mut ask(&connection, &pair(SECRET)).await).await, CompanionReply::Accepted);

    let (mut send, mut recv) = connection.open_bi().await.unwrap();
    let oversized = u32::try_from(MAX_COMPANION_REQUEST_BYTES + 1).unwrap();
    send.write_all(&oversized.to_be_bytes()).await.unwrap();
    assert_eq!(
        reply(&mut recv).await,
        CompanionReply::Refused { code: "companion_malformed_request".to_owned() }
    );

    let mut stream = ask(&connection, &CompanionRequest::Approvals).await;
    assert_eq!(reply(&mut stream).await, CompanionReply::Accepted);
    *phones.offered.lock().unwrap() = false;
    phones.paired.lock().unwrap().clear();
    refused(&connection).await;
    assert!(stream.read_exact(&mut [0; 1]).await.is_err());
}
