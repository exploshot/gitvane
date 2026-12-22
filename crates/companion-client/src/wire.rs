use iroh::endpoint::{
    Connection, ConnectionError, RecvStream, SendStream, TransportErrorCode, VarInt,
};
use shared_errors::{
    CompanionRejection, Error, Result, TransportCause, canonical_error_code, error_class_for_code,
};
use shared_types::companion::{
    COMPANION_CLOSE_BUSY, COMPANION_CLOSE_INTERNAL, COMPANION_CLOSE_REFUSED,
    COMPANION_FRAME_LENGTH_BYTES, CompanionReply, CompanionRequest, CompanionRun, CompanionRunStep,
    MAX_COMPANION_REPLY_BYTES, MAX_COMPANION_REQUEST_BYTES, companion_frame,
    companion_frame_length,
};
use team_docs::Zeroizing;
use tokio::sync::Mutex;

use crate::host::{LOST_AFTER, lost, rejected};

const TLS_UNKNOWN_CA: u8 = 48;
const TLS_DECRYPT_ERROR: u8 = 51;
const HOST_REFUSED: &str = "the computer refused the request";

pub(crate) type Frame = Zeroizing<Vec<u8>>;

pub(crate) fn encode(request: &CompanionRequest) -> Result<Frame> {
    companion_frame(request, MAX_COMPANION_REQUEST_BYTES)
        .map(Zeroizing::new)
        .ok_or_else(|| rejected(CompanionRejection::MalformedRequest))
}

pub(crate) fn failure(connection: &Connection, host: &str) -> Error {
    match connection.close_reason() {
        Some(reason) => connection_failure(&reason, host),
        None => lost(host, TransportCause::Protocol),
    }
}

fn host_key_rejected(code: TransportErrorCode) -> bool {
    [TLS_UNKNOWN_CA, TLS_DECRYPT_ERROR].map(TransportErrorCode::crypto).contains(&code)
}

pub(crate) fn connection_failure(reason: &ConnectionError, host: &str) -> Error {
    match reason {
        ConnectionError::ApplicationClosed(close)
            if close.error_code == VarInt::from_u32(COMPANION_CLOSE_REFUSED) =>
        {
            rejected(CompanionRejection::NotPaired)
        }
        ConnectionError::ApplicationClosed(close)
            if close.error_code == VarInt::from_u32(COMPANION_CLOSE_BUSY) =>
        {
            rejected(CompanionRejection::Busy)
        }
        ConnectionError::ApplicationClosed(close)
            if close.error_code == VarInt::from_u32(COMPANION_CLOSE_INTERNAL) =>
        {
            rejected(CompanionRejection::HostUnavailable)
        }
        ConnectionError::TransportError(error) if host_key_rejected(error.code) => {
            lost(host, TransportCause::HostKey)
        }
        ConnectionError::TimedOut => lost(host, TransportCause::TimedOut),
        _ => lost(host, TransportCause::Unreachable),
    }
}

fn refusal(code: &str) -> Error {
    let not_paired = rejected(CompanionRejection::NotPaired);
    if code == not_paired.code() {
        return not_paired;
    }
    match (canonical_error_code(code), error_class_for_code(code)) {
        (Some(code), Some(class)) => {
            Error::RemoteCall { code, class, message: HOST_REFUSED.to_owned() }
        }
        _ => rejected(CompanionRejection::HostRefused),
    }
}

pub(crate) fn accepted(reply: CompanionReply) -> Result<CompanionReply> {
    match reply {
        CompanionReply::Refused { code } => Err(refusal(&code)),
        reply => Ok(reply),
    }
}

struct Received {
    stream: RecvStream,
    pending: Vec<u8>,
}

pub(crate) struct Answers {
    connection: Connection,
    host: String,
    received: Mutex<Received>,
}

impl Answers {
    pub(crate) async fn open(connection: &Connection, host: &str) -> Result<(SendStream, Self)> {
        let (send, stream) = tokio::time::timeout(LOST_AFTER, connection.open_bi())
            .await
            .map_err(|_| lost(host, TransportCause::TimedOut))?
            .map_err(|_| failure(connection, host))?;
        let received = Mutex::new(Received { stream, pending: Vec::new() });
        Ok((send, Self { connection: connection.clone(), host: host.to_owned(), received }))
    }

    pub(crate) async fn ask(connection: &Connection, host: &str, frame: &Frame) -> Result<Self> {
        let (send, answers) = Self::open(connection, host).await?;
        answers.send(send, frame).await?;
        Ok(answers)
    }

    pub(crate) async fn send(&self, mut send: SendStream, frame: &Frame) -> Result<()> {
        send.write_all(frame).await.map_err(|_| self.failure())?;
        send.finish().map_err(|_| self.failure())
    }

    pub(crate) async fn read(&self) -> Result<Option<CompanionReply>> {
        let mut received = self.received.lock().await;
        let Received { stream, pending } = &mut *received;
        loop {
            if let Some(reply) = self.take(pending)? {
                return Ok(Some(reply));
            }
            let chunk =
                stream.read_chunk(MAX_COMPANION_REPLY_BYTES).await.map_err(|_| self.failure())?;
            match chunk {
                Some(bytes) => pending.extend_from_slice(&bytes),
                None if pending.is_empty() => return Ok(None),
                None => return Err(self.protocol()),
            }
        }
    }

    pub(crate) async fn one(&self) -> Result<CompanionReply> {
        self.read().await?.ok_or_else(|| self.protocol())
    }

    fn take(&self, pending: &mut Vec<u8>) -> Result<Option<CompanionReply>> {
        let Some((prefix, rest)) = pending.split_first_chunk::<COMPANION_FRAME_LENGTH_BYTES>()
        else {
            return Ok(None);
        };
        let length = companion_frame_length(*prefix, MAX_COMPANION_REPLY_BYTES)
            .ok_or_else(|| self.protocol())?;
        let Some(body) = rest.get(..length) else {
            return Ok(None);
        };
        let reply = serde_json::from_slice(body).map_err(|_| self.protocol())?;
        pending.drain(..COMPANION_FRAME_LENGTH_BYTES + length);
        Ok(Some(reply))
    }

    fn failure(&self) -> Error {
        failure(&self.connection, &self.host)
    }

    pub(crate) fn protocol(&self) -> Error {
        lost(&self.host, TransportCause::Protocol)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunEvent {
    Run(CompanionRun),
    Step(CompanionRunStep),
    LiveOutput(String),
    Output(String),
}

pub struct RunWatch {
    pub(crate) answers: Answers,
}

impl RunWatch {
    pub async fn next(&self) -> Result<Option<RunEvent>> {
        let Some(reply) = self.answers.read().await? else {
            return Ok(None);
        };
        match accepted(reply)? {
            CompanionReply::Run { run } => Ok(Some(RunEvent::Run(run))),
            CompanionReply::Step { step } => Ok(Some(RunEvent::Step(step))),
            CompanionReply::LiveOutput { text } => Ok(Some(RunEvent::LiveOutput(text))),
            CompanionReply::Output { text } => Ok(Some(RunEvent::Output(text))),
            _ => Err(self.answers.protocol()),
        }
    }
}
