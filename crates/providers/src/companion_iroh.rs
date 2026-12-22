use std::sync::Arc;
use std::time::Duration;

use futures_util::future::BoxFuture;
use iroh::Endpoint;
use iroh::endpoint::{Connection, RecvStream, SendStream, VarInt};
use shared_errors::{CompanionRejection, Error, Result, TransportCause};
use shared_types::companion::{CompanionReply, CompanionRequest};
use team_docs::DeviceId;
use tokio::sync::{Mutex, Semaphore, mpsc};
use tokio::task::JoinSet;

use crate::team_document_iroh::HANDSHAKE_TIMEOUT;

pub const COMPANION_ALPN: &[u8] = b"gitvane/rpc/0";
pub const MAX_COMPANION_REQUEST_BYTES: usize = 4 * 1024;
pub const MAX_COMPANION_REPLY_BYTES: usize = 512 * 1024;
const FRAME_LENGTH_BYTES: usize = size_of::<u32>();
const MAX_COMPANION_SESSIONS: usize = 8;
const MAX_PAIRING_SESSIONS: usize = 2;
const MAX_REQUESTS_PER_SESSION: u32 = 16;
const SESSION_RECEIVE_WINDOW: u32 = 128 * 1024;
const REPLY_QUEUE: usize = 16;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const ADMISSION_INTERVAL: Duration = Duration::from_secs(1);
const REFUSAL_LINGER: Duration = Duration::from_secs(2);
const CLOSE_REFUSED: u32 = 1;
const CLOSE_BUSY: u32 = 2;
const CLOSE_REASON_REFUSED: &[u8] = b"not paired";
const CLOSE_REASON_BUSY: &[u8] = b"too many sessions";
const REPLY_TOO_LARGE: &str = "companion reply exceeds its size limit";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompanionAdmission {
    Paired,
    Pairing,
    Refused,
}

pub trait CompanionService: Send + Sync + 'static {
    fn admission(&self, device: &DeviceId) -> Result<CompanionAdmission>;

    fn idle(&self) -> Result<bool>;

    fn answer(
        &self,
        device: DeviceId,
        request: CompanionRequest,
        replies: mpsc::Sender<CompanionReply>,
    ) -> BoxFuture<'_, Result<()>>;
}

pub(crate) struct CompanionGate {
    service: Arc<dyn CompanionService>,
    sessions: Semaphore,
    pairings: Semaphore,
    listening: Mutex<()>,
    resting: Vec<Vec<u8>>,
}

impl CompanionGate {
    pub(crate) fn new(service: Arc<dyn CompanionService>, resting: Vec<Vec<u8>>) -> Self {
        Self {
            service,
            sessions: Semaphore::new(MAX_COMPANION_SESSIONS),
            pairings: Semaphore::new(MAX_PAIRING_SESSIONS),
            listening: Mutex::new(()),
            resting,
        }
    }

    pub(crate) async fn listen(&self, endpoint: &Endpoint) {
        let _listening = self.listening.lock().await;
        let mut alpns = self.resting.clone();
        if !alpns.iter().any(|alpn| alpn == COMPANION_ALPN) {
            alpns.push(COMPANION_ALPN.to_vec());
        }
        endpoint.set_alpns(alpns);
    }

    pub(crate) async fn rest(&self, endpoint: &Endpoint) -> Result<()> {
        let _listening = self.listening.lock().await;
        if self.service.idle()? {
            endpoint.set_alpns(self.resting.clone());
        }
        Ok(())
    }

    pub(crate) async fn serve(&self, connection: Connection) {
        let device = DeviceId::from_bytes(*connection.remote_id().as_bytes());
        if let Err(error) = self.session(&connection, device).await {
            tracing::warn!(
                device = %device.fingerprint(),
                code = error.code(),
                "companion session refused"
            );
            connection.close(VarInt::from_u32(CLOSE_REFUSED), CLOSE_REASON_REFUSED);
        }
    }

    async fn session(&self, connection: &Connection, device: DeviceId) -> Result<()> {
        match self.service.admission(&device)? {
            CompanionAdmission::Paired => {}
            CompanionAdmission::Refused => return Err(rejected(CompanionRejection::NotPaired)),
            CompanionAdmission::Pairing => {
                let Ok(_pairing) = self.pairings.try_acquire() else {
                    return refuse_busy(connection);
                };
                self.pair(connection, device).await?;
            }
        }
        let Ok(_session) = self.sessions.try_acquire() else {
            return refuse_busy(connection);
        };
        connection.set_receive_window(VarInt::from_u32(SESSION_RECEIVE_WINDOW));
        connection.set_max_concurrent_bi_streams(VarInt::from_u32(MAX_REQUESTS_PER_SESSION));
        let mut requests = JoinSet::new();
        let mut admitted = tokio::time::interval(ADMISSION_INTERVAL);
        loop {
            tokio::select! {
                _ = admitted.tick() => require_paired(self.service.as_ref(), &device)?,
                accepted = connection.accept_bi() => {
                    let Ok((send, recv)) = accepted else {
                        return Ok(());
                    };
                    requests.spawn(answer(Arc::clone(&self.service), device, send, recv));
                }
                Some(ended) = requests.join_next(), if !requests.is_empty() => match ended {
                    Ok(Ok(())) => {}
                    Ok(Err(error)) => {
                        tracing::debug!(code = error.code(), "companion request ended early");
                    }
                    Err(error) => tracing::warn!(%error, "companion request task failed"),
                },
            }
        }
    }

    async fn pair(&self, connection: &Connection, device: DeviceId) -> Result<()> {
        let (send, recv) = tokio::time::timeout(HANDSHAKE_TIMEOUT, connection.accept_bi())
            .await
            .map_err(|_| transport(&device, TransportCause::TimedOut))?
            .map_err(|_| transport(&device, TransportCause::Protocol))?;
        tokio::select! {
            answered = answer(Arc::clone(&self.service), device, send, recv) => answered?,
            _ = connection.closed() => return Err(transport(&device, TransportCause::Protocol)),
        }
        let paired = require_paired(self.service.as_ref(), &device);
        if paired.is_err() {
            tokio::select! {
                _ = connection.closed() => {}
                () = tokio::time::sleep(REFUSAL_LINGER) => {}
            }
        }
        paired
    }
}

fn refuse_busy(connection: &Connection) -> Result<()> {
    connection.close(VarInt::from_u32(CLOSE_BUSY), CLOSE_REASON_BUSY);
    Ok(())
}

fn require_paired(service: &dyn CompanionService, device: &DeviceId) -> Result<()> {
    match service.admission(device)? {
        CompanionAdmission::Paired => Ok(()),
        CompanionAdmission::Pairing | CompanionAdmission::Refused => {
            Err(rejected(CompanionRejection::NotPaired))
        }
    }
}

async fn answer(
    service: Arc<dyn CompanionService>,
    device: DeviceId,
    mut send: SendStream,
    mut recv: RecvStream,
) -> Result<()> {
    let request = tokio::time::timeout(REQUEST_TIMEOUT, read_request(&mut recv))
        .await
        .map_err(|_| transport(&device, TransportCause::TimedOut))?;
    let answered = match request {
        Err(error) => Err(error),
        Ok(request) => {
            let (replies, mut queued) = mpsc::channel(REPLY_QUEUE);
            let writer = async {
                while let Some(reply) = queued.recv().await {
                    write_reply(&mut send, &device, &reply).await?;
                }
                Ok::<_, Error>(())
            };
            let answering = service.answer(device, request, replies);
            tokio::pin!(answering);
            tokio::pin!(writer);
            tokio::select! {
                answered = &mut answering => {
                    writer.await?;
                    answered
                }
                written = &mut writer => {
                    written?;
                    answering.await
                }
            }
        }
    };
    if let Err(error) = answered {
        tracing::info!(
            device = %device.fingerprint(),
            code = error.code(),
            "companion request refused"
        );
        let refused = CompanionReply::Refused { code: error.code().to_owned() };
        write_reply(&mut send, &device, &refused).await?;
    }
    send.finish().map_err(|_| transport(&device, TransportCause::Protocol))
}

async fn read_request(recv: &mut RecvStream) -> Result<CompanionRequest> {
    let malformed = || rejected(CompanionRejection::MalformedRequest);
    let mut length = [0; FRAME_LENGTH_BYTES];
    recv.read_exact(&mut length).await.map_err(|_| malformed())?;
    let length = usize::try_from(u32::from_be_bytes(length)).map_err(|_| malformed())?;
    if length > MAX_COMPANION_REQUEST_BYTES {
        return Err(malformed());
    }
    let mut body = vec![0; length];
    recv.read_exact(&mut body).await.map_err(|_| malformed())?;
    serde_json::from_slice(&body).map_err(|_| malformed())
}

async fn write_reply(
    send: &mut SendStream,
    device: &DeviceId,
    reply: &CompanionReply,
) -> Result<()> {
    let too_large = || Error::Ipc { detail: REPLY_TOO_LARGE.to_owned() };
    let body = serde_json::to_vec(reply).map_err(|_| too_large())?;
    if body.len() > MAX_COMPANION_REPLY_BYTES {
        return Err(too_large());
    }
    let length = u32::try_from(body.len()).map_err(|_| too_large())?;
    let protocol = |_| transport(device, TransportCause::Protocol);
    send.write_all(&length.to_be_bytes()).await.map_err(protocol)?;
    send.write_all(&body).await.map_err(protocol)
}

fn rejected(reason: CompanionRejection) -> Error {
    Error::Companion { reason }
}

fn transport(device: &DeviceId, cause: TransportCause) -> Error {
    Error::Transport { host: device.fingerprint(), username: None, cause }
}
