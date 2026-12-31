use serde::Serialize;
use serde::de::DeserializeOwned;
use shared_errors::{Error, Result, WebviewWireRejection};

use crate::limits::{MAX_MESSAGE_BYTES, MESSAGE_LENGTH_PREFIX_BYTES};

fn too_large() -> Error {
    Error::WebviewWire { reason: WebviewWireRejection::MessageTooLarge }
}

fn malformed() -> Error {
    Error::WebviewWire { reason: WebviewWireRejection::Malformed }
}

pub fn encode(message: &impl Serialize) -> Result<Vec<u8>> {
    let mut frame = vec![0u8; MESSAGE_LENGTH_PREFIX_BYTES];
    serde_json::to_writer(&mut frame, message).map_err(|_| malformed())?;
    let body_len = frame.len() - MESSAGE_LENGTH_PREFIX_BYTES;
    if body_len > MAX_MESSAGE_BYTES {
        return Err(too_large());
    }
    let prefix = u32::try_from(body_len).map_err(|_| too_large())?.to_be_bytes();
    frame[..MESSAGE_LENGTH_PREFIX_BYTES].copy_from_slice(&prefix);
    Ok(frame)
}

pub fn decode<T: DeserializeOwned>(pending: &mut Vec<u8>) -> Result<Option<T>> {
    let Some((prefix, rest)) = pending.split_first_chunk::<MESSAGE_LENGTH_PREFIX_BYTES>() else {
        return Ok(None);
    };
    let body_len = usize::try_from(u32::from_be_bytes(*prefix)).map_err(|_| too_large())?;
    if body_len > MAX_MESSAGE_BYTES {
        return Err(too_large());
    }
    let Some(body) = rest.get(..body_len) else {
        return Ok(None);
    };
    let message = serde_json::from_slice(body).map_err(|_| malformed())?;
    pending.drain(..MESSAGE_LENGTH_PREFIX_BYTES + body_len);
    Ok(Some(message))
}
