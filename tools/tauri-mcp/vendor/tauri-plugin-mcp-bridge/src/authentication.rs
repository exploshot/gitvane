use std::io::{Error, ErrorKind};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request};
use tokio_tungstenite::tungstenite::http::header::{AUTHORIZATION, HOST, ORIGIN};
use tokio_tungstenite::tungstenite::http::StatusCode;

const TOKEN_ENVIRONMENT: &str = "GITVANE_MCP_TOKEN";
const TOKEN_HEX_LENGTH: usize = 64;

#[derive(Clone)]
pub struct AuthPolicy {
    authorization: Vec<u8>,
    host: String,
    consumed: Arc<AtomicBool>,
}

impl AuthPolicy {
    pub fn from_environment(address: SocketAddr) -> Result<Self, Error> {
        let token = std::env::var(TOKEN_ENVIRONMENT)
            .map_err(|_| Error::new(ErrorKind::PermissionDenied, "MCP bridge token is missing"))?;
        Self::new(address, &token)
    }

    pub fn new(address: SocketAddr, token: &str) -> Result<Self, Error> {
        if address.ip() != IpAddr::V4(Ipv4Addr::LOCALHOST) || address.port() == 0 {
            return Err(Error::new(
                ErrorKind::PermissionDenied,
                "MCP bridge requires an explicit IPv4 loopback address and port",
            ));
        }
        if token.len() != TOKEN_HEX_LENGTH || !token.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(Error::new(
                ErrorKind::PermissionDenied,
                "MCP bridge requires a 32-byte hexadecimal token",
            ));
        }
        Ok(Self {
            authorization: format!("Bearer {token}").into_bytes(),
            host: address.to_string(),
            consumed: Arc::new(AtomicBool::new(false)),
        })
    }

    pub fn authorize(&self, request: &Request, peer: SocketAddr) -> Result<(), ErrorResponse> {
        let headers = request.headers();
        if !peer.ip().is_loopback() || headers.contains_key(ORIGIN) {
            return Err(reject(StatusCode::FORBIDDEN));
        }
        if headers.get_all(HOST).iter().count() != 1 {
            return Err(reject(StatusCode::FORBIDDEN));
        }
        let Some(host) = headers.get(HOST) else {
            return Err(reject(StatusCode::FORBIDDEN));
        };
        if host.as_bytes() != self.host.as_bytes() {
            return Err(reject(StatusCode::FORBIDDEN));
        }
        if headers.get_all(AUTHORIZATION).iter().count() != 1 {
            return Err(reject(StatusCode::UNAUTHORIZED));
        }
        let Some(authorization) = headers.get(AUTHORIZATION) else {
            return Err(reject(StatusCode::UNAUTHORIZED));
        };
        if !equal_bytes(authorization.as_bytes(), &self.authorization) {
            return Err(reject(StatusCode::UNAUTHORIZED));
        }
        if self.consumed.swap(true, Ordering::AcqRel) {
            return Err(reject(StatusCode::UNAUTHORIZED));
        }
        Ok(())
    }
}

fn equal_bytes(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    left.iter().zip(right).fold(0_u8, |difference, (a, b)| difference | (a ^ b)) == 0
}

fn reject(status: StatusCode) -> ErrorResponse {
    let mut response = ErrorResponse::new(Some("MCP bridge connection rejected".to_string()));
    *response.status_mut() = status;
    response
}
