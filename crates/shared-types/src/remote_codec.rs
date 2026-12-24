use std::io::{self, Write};

use crate::remote_protocol::{
    CancelNotification, ClientHello, MAX_CHUNKED_REQUEST_BYTES, MAX_CHUNKED_REQUEST_FRAMING_BYTES,
    MAX_CHUNKED_REQUEST_WIRE_BYTES, MAX_LFS_STORE_BASE64_BYTES, MAX_REQUEST_BYTES,
    MAX_RESPONSE_BYTES, MIN_FRAME_BYTES, REMOTE_PROTOCOL_VERSION, RemoteGrantId,
    RemoteIncarnationId, RemoteSessionId, RequestId, RpcMethod, RpcRequest, RpcResponse,
    SERVER_VERSION_REFUSAL_KIND, ServerVersionRefusal, ServerVersionRefusalKind, ServerWelcome,
};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use shared_errors::{Error, RemoteProtocolRefusal, Result};

#[derive(Debug, Clone)]
pub struct ProtocolBinding {
    session: RemoteSessionId,
    incarnation: RemoteIncarnationId,
    request_bytes: usize,
    response_bytes: usize,
}

impl ProtocolBinding {
    pub fn from_welcome(hello: &ClientHello, welcome: &ServerWelcome) -> Result<Self> {
        validate_version(hello.protocol_version)?;
        validate_version(welcome.protocol_version)?;
        if hello.client_nonce != welcome.client_nonce {
            return Err(refusal(RemoteProtocolRefusal::NonceMismatch));
        }
        if !(MIN_FRAME_BYTES..=MAX_REQUEST_BYTES).contains(&welcome.request_bytes)
            || !(MIN_FRAME_BYTES..=MAX_RESPONSE_BYTES).contains(&welcome.response_bytes)
        {
            return Err(refusal(RemoteProtocolRefusal::InvalidLimits));
        }
        Ok(Self {
            session: welcome.session_id.clone(),
            incarnation: welcome.incarnation.clone(),
            request_bytes: welcome.request_bytes,
            response_bytes: welcome.response_bytes,
        })
    }

    pub fn validate_cancel(&self, cancel: &CancelNotification) -> Result<()> {
        self.validate(cancel.protocol_version, &cancel.session_id, &cancel.incarnation)
    }

    pub fn decode_request<P: DeserializeOwned>(&self, bytes: &[u8]) -> Result<RpcRequest<P>> {
        let request: RpcRequest<P> = decode(bytes, self.request_bytes)?;
        self.validate(request.protocol_version, &request.session_id, &request.incarnation)?;
        Ok(request)
    }

    pub fn encode_request<P: Serialize>(&self, request: &RpcRequest<P>) -> Result<Vec<u8>> {
        self.validate(request.protocol_version, &request.session_id, &request.incarnation)?;
        encode(request, self.request_bytes)
    }

    pub fn encode_transfer_request<P: Serialize>(
        &self,
        request: &RpcRequest<P>,
    ) -> Result<Vec<u8>> {
        self.validate(request.protocol_version, &request.session_id, &request.incarnation)?;
        let bytes = encode(request, self.transfer_request_limit(request.method))?;
        if chunked_method(request.method) {
            validate_decoded_payload(&bytes, request.method)?;
        }
        Ok(bytes)
    }

    pub fn transfer_request_len<P: Serialize>(&self, request: &RpcRequest<P>) -> Result<usize> {
        self.validate(request.protocol_version, &request.session_id, &request.incarnation)?;
        encoded_len(request, self.transfer_request_limit(request.method))
    }

    fn transfer_request_limit(&self, method: RpcMethod) -> usize {
        if chunked_method(method) { MAX_CHUNKED_REQUEST_WIRE_BYTES } else { self.request_bytes }
    }

    pub fn decode_transfer_request<P: DeserializeOwned>(
        &self,
        bytes: &[u8],
    ) -> Result<RpcRequest<P>> {
        if bytes.len() > MAX_CHUNKED_REQUEST_WIRE_BYTES {
            return Err(refusal(RemoteProtocolRefusal::FrameTooLarge));
        }
        RequestTransferBudget::default().accept(bytes)?;
        let method = transfer_method(bytes)?;
        validate_decoded_payload(bytes, method)?;
        let request: RpcRequest<P> = decode(bytes, MAX_CHUNKED_REQUEST_WIRE_BYTES)?;
        self.validate(request.protocol_version, &request.session_id, &request.incarnation)?;
        if !chunked_method(request.method) || bytes.len() <= self.request_bytes {
            return Err(refusal(RemoteProtocolRefusal::InvalidEnvelope));
        }
        Ok(request)
    }

    pub fn decode_response<R: DeserializeOwned, P>(
        &self,
        bytes: &[u8],
        pending: &RpcRequest<P>,
    ) -> Result<RpcResponse<R>> {
        let response: RpcResponse<R> = decode(bytes, self.response_bytes)?;
        self.validate_response(&response, pending)?;
        Ok(response)
    }

    pub fn encode_response<R: Serialize, P>(
        &self,
        response: &RpcResponse<R>,
        request: &RpcRequest<P>,
    ) -> Result<Vec<u8>> {
        self.validate_response(response, request)?;
        encode(response, self.response_bytes)
    }

    fn validate_response<R, P>(
        &self,
        response: &RpcResponse<R>,
        request: &RpcRequest<P>,
    ) -> Result<()> {
        self.validate(request.protocol_version, &request.session_id, &request.incarnation)?;
        let (version, session, incarnation, id, grant) = match response {
            RpcResponse::Success(value) => (
                value.protocol_version,
                &value.session_id,
                &value.incarnation,
                value.id,
                &value.grant_id,
            ),
            RpcResponse::Failure(value) => (
                value.protocol_version,
                &value.session_id,
                &value.incarnation,
                value.id,
                &value.grant_id,
            ),
        };
        self.validate(version, session, incarnation)?;
        if id != request.id || grant != &request.grant_id {
            return Err(refusal(RemoteProtocolRefusal::ResponseMismatch));
        }
        Ok(())
    }

    fn validate(
        &self,
        version: u16,
        session: &RemoteSessionId,
        incarnation: &RemoteIncarnationId,
    ) -> Result<()> {
        validate_version(version)?;
        if session != &self.session {
            return Err(refusal(RemoteProtocolRefusal::SessionMismatch));
        }
        if incarnation != &self.incarnation {
            return Err(refusal(RemoteProtocolRefusal::IncarnationMismatch));
        }
        Ok(())
    }
}

pub struct RequestReplayGuard {
    binding: ProtocolBinding,
    last_accepted: Option<RequestId>,
}

impl RequestReplayGuard {
    pub fn new(binding: ProtocolBinding) -> Self {
        Self { binding, last_accepted: None }
    }

    pub fn accept<P>(
        &mut self,
        request: &RpcRequest<P>,
        server_resolved_grant: &RemoteGrantId,
    ) -> Result<()> {
        self.binding.validate(
            request.protocol_version,
            &request.session_id,
            &request.incarnation,
        )?;
        if &request.grant_id != server_resolved_grant {
            return Err(refusal(RemoteProtocolRefusal::GrantMismatch));
        }
        if self.last_accepted.is_some_and(|previous| request.id <= previous) {
            return Err(refusal(RemoteProtocolRefusal::ReplayedRequest));
        }
        self.last_accepted = Some(request.id);
        Ok(())
    }
}

pub fn decode_hello(bytes: &[u8]) -> Result<ClientHello> {
    let hello = decode_hello_unchecked(bytes)?;
    validate_version(hello.protocol_version)?;
    Ok(hello)
}

pub fn decode_hello_unchecked(bytes: &[u8]) -> Result<ClientHello> {
    decode(bytes, MIN_FRAME_BYTES)
}

pub fn decode_welcome(bytes: &[u8], hello: &ClientHello) -> Result<ServerWelcome> {
    let frame: Value = decode(bytes, MIN_FRAME_BYTES)?;
    if frame.get("kind").and_then(Value::as_str) == Some(SERVER_VERSION_REFUSAL_KIND) {
        let version_refusal: ServerVersionRefusal = serde_json::from_value(frame)
            .map_err(|_| refusal(RemoteProtocolRefusal::InvalidEnvelope))?;
        if version_refusal.client_version != hello.protocol_version
            || version_refusal.server_version == version_refusal.client_version
        {
            return Err(refusal(RemoteProtocolRefusal::InvalidEnvelope));
        }
        return Err(Error::RemoteProtocolVersionMismatch {
            server_version: version_refusal.server_version,
            client_version: version_refusal.client_version,
        });
    }
    let welcome: ServerWelcome = serde_json::from_value(frame)
        .map_err(|_| refusal(RemoteProtocolRefusal::InvalidEnvelope))?;
    ProtocolBinding::from_welcome(hello, &welcome)?;
    Ok(welcome)
}

pub fn encode_hello(hello: &ClientHello) -> Result<Vec<u8>> {
    validate_version(hello.protocol_version)?;
    encode(hello, MIN_FRAME_BYTES)
}

pub fn encode_welcome(welcome: &ServerWelcome, hello: &ClientHello) -> Result<Vec<u8>> {
    ProtocolBinding::from_welcome(hello, welcome)?;
    encode(welcome, MIN_FRAME_BYTES)
}

pub fn encode_version_refusal(client_version: u16) -> Result<Vec<u8>> {
    encode(
        &ServerVersionRefusal {
            kind: ServerVersionRefusalKind::ProtocolVersionRefusal,
            server_version: REMOTE_PROTOCOL_VERSION,
            client_version,
        },
        MIN_FRAME_BYTES,
    )
}

fn validate_version(version: u16) -> Result<()> {
    if version != REMOTE_PROTOCOL_VERSION {
        return Err(refusal(RemoteProtocolRefusal::UnsupportedVersion));
    }
    Ok(())
}

fn decode<T: DeserializeOwned>(bytes: &[u8], limit: usize) -> Result<T> {
    if bytes.len() > limit {
        return Err(refusal(RemoteProtocolRefusal::FrameTooLarge));
    }
    serde_json::from_slice(bytes).map_err(|_| refusal(RemoteProtocolRefusal::InvalidEnvelope))
}

fn validate_decoded_payload(bytes: &[u8], method: RpcMethod) -> Result<()> {
    let envelope: Value = serde_json::from_slice(bytes)
        .map_err(|_| refusal(RemoteProtocolRefusal::InvalidEnvelope))?;
    let params =
        envelope.get("params").ok_or_else(|| refusal(RemoteProtocolRefusal::InvalidEnvelope))?;
    let (decoded_bytes, largest_string) = decoded_size(params);
    let limit = decoded_request_limit(method);
    if largest_string > limit || decoded_bytes > limit + MAX_CHUNKED_REQUEST_FRAMING_BYTES {
        return Err(refusal(RemoteProtocolRefusal::FrameTooLarge));
    }
    Ok(())
}

fn decoded_size(value: &Value) -> (usize, usize) {
    match value {
        Value::Null => (4, 0),
        Value::Bool(value) => (if *value { 4 } else { 5 }, 0),
        Value::Number(value) => (value.to_string().len(), 0),
        Value::String(value) => (value.len() + 2, value.len()),
        Value::Array(values) => values.iter().fold((2, 0), |(size, largest), value| {
            let (next, next_largest) = decoded_size(value);
            (size.saturating_add(next + 1), largest.max(next_largest))
        }),
        Value::Object(values) => values.iter().fold((2, 0), |(size, largest), (key, value)| {
            let (next, next_largest) = decoded_size(value);
            (size.saturating_add(key.len() + next + 4), largest.max(next_largest))
        }),
    }
}

struct FrameWriter {
    bytes: Vec<u8>,
    limit: usize,
    exceeded: bool,
}

struct FrameCounter {
    len: usize,
    limit: usize,
    exceeded: bool,
}

impl Write for FrameCounter {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        if buffer.len() > self.limit - self.len {
            self.exceeded = true;
            return Err(io::Error::from(io::ErrorKind::FileTooLarge));
        }
        self.len += buffer.len();
        Ok(buffer.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn encoded_len(value: &impl Serialize, limit: usize) -> Result<usize> {
    let mut writer = FrameCounter { len: 0, limit, exceeded: false };
    if serde_json::to_writer(&mut writer, value).is_err() {
        let reason = if writer.exceeded {
            RemoteProtocolRefusal::FrameTooLarge
        } else {
            RemoteProtocolRefusal::InvalidEnvelope
        };
        return Err(refusal(reason));
    }
    Ok(writer.len)
}

impl Write for FrameWriter {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        if buffer.len() > self.limit - self.bytes.len() {
            self.exceeded = true;
            return Err(io::Error::from(io::ErrorKind::FileTooLarge));
        }
        self.bytes.extend_from_slice(buffer);
        Ok(buffer.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn encode(value: &impl Serialize, limit: usize) -> Result<Vec<u8>> {
    let mut writer = FrameWriter { bytes: Vec::new(), limit, exceeded: false };
    if serde_json::to_writer(&mut writer, value).is_err() {
        let reason = if writer.exceeded {
            RemoteProtocolRefusal::FrameTooLarge
        } else {
            RemoteProtocolRefusal::InvalidEnvelope
        };
        return Err(refusal(reason));
    }
    Ok(writer.bytes)
}

fn refusal(reason: RemoteProtocolRefusal) -> Error {
    Error::RemoteProtocol { reason }
}

fn chunked_method(method: RpcMethod) -> bool {
    matches!(method, RpcMethod::RepositoryMutation | RpcMethod::RepositoryLfsStore)
}

fn decoded_request_limit(method: RpcMethod) -> usize {
    match method {
        RpcMethod::RepositoryLfsStore => MAX_LFS_STORE_BASE64_BYTES,
        _ => MAX_CHUNKED_REQUEST_BYTES,
    }
}

fn transfer_method(bytes: &[u8]) -> Result<RpcMethod> {
    struct MethodVisitor<'a>(&'a mut Option<RpcMethod>);
    impl<'de> serde::de::Visitor<'de> for MethodVisitor<'_> {
        type Value = ();
        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("a request method before its parameters")
        }
        fn visit_map<A: serde::de::MapAccess<'de>>(
            self,
            mut map: A,
        ) -> std::result::Result<Self::Value, A::Error> {
            while let Some(key) = map.next_key::<&str>()? {
                if key == "method" {
                    *self.0 = Some(map.next_value()?);
                    return Ok(());
                }
                if key == "params" {
                    return Err(serde::de::Error::custom("method required before parameters"));
                }
                map.next_value::<serde::de::IgnoredAny>()?;
            }
            Err(serde::de::Error::missing_field("method"))
        }
    }
    use serde::de::Deserializer as _;
    let mut method = None;
    let scanned =
        serde_json::Deserializer::from_slice(bytes).deserialize_map(MethodVisitor(&mut method));
    match (method, scanned) {
        (Some(method), _) if chunked_method(method) => Ok(method),
        _ => Err(refusal(RemoteProtocolRefusal::InvalidEnvelope)),
    }
}

#[derive(Default)]
pub struct RequestTransferBudget {
    limit: Option<usize>,
    decoded: usize,
    string_bytes: usize,
    in_string: bool,
    escaped: bool,
    unicode_digits: u8,
    unicode_value: u32,
}

impl RequestTransferBudget {
    pub fn accept(&mut self, bytes: &[u8]) -> Result<()> {
        let limit = match self.limit {
            Some(limit) => limit,
            None => {
                let limit = decoded_request_limit(transfer_method(bytes)?);
                self.limit = Some(limit);
                limit
            }
        };
        for &byte in bytes {
            let added = if self.unicode_digits > 0 {
                let digit = (byte as char)
                    .to_digit(16)
                    .ok_or_else(|| refusal(RemoteProtocolRefusal::InvalidEnvelope))?;
                self.unicode_value = (self.unicode_value << 4) | digit;
                self.unicode_digits -= 1;
                if self.unicode_digits == 0 {
                    match self.unicode_value {
                        0..=0x7f => 1,
                        0x80..=0x7ff | 0xd800..=0xdfff => 2,
                        _ => 3,
                    }
                } else {
                    0
                }
            } else if self.escaped {
                self.escaped = false;
                if byte == b'u' {
                    self.unicode_digits = 4;
                    self.unicode_value = 0;
                    0
                } else {
                    1
                }
            } else if self.in_string && byte == b'\\' {
                self.escaped = true;
                0
            } else {
                if byte == b'"' {
                    self.in_string = !self.in_string;
                    self.string_bytes = 0;
                }
                1
            };
            self.decoded += added;
            if self.in_string {
                self.string_bytes += added;
            }
            if self.decoded > limit + MAX_CHUNKED_REQUEST_FRAMING_BYTES
                || self.string_bytes > limit + 1
            {
                return Err(refusal(RemoteProtocolRefusal::FrameTooLarge));
            }
        }
        Ok(())
    }
}
