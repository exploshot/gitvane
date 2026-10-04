use agents::microvm::session::SessionGateway;
use providers::egress::{Gateway, GatewayCapability};
use shared_errors::{Error, MicroVmRefusal, MicroVmSessionId, MicroVmStage, Result};
use std::collections::HashMap;
use std::sync::Mutex;

const SESSION_NONCE_BYTES: usize = 32;

struct SessionCapability {
    gateway: Gateway,
    nonce: [u8; SESSION_NONCE_BYTES],
    revision: u64,
    revoked: bool,
}

pub struct ProviderSessionGateway {
    sessions: Mutex<HashMap<MicroVmSessionId, SessionCapability>>,
}

impl ProviderSessionGateway {
    pub fn new() -> Self {
        Self { sessions: Mutex::new(HashMap::new()) }
    }

    pub fn open(
        &self,
        session: &MicroVmSessionId,
        nonce: &[u8],
        revision: u64,
        capability: &[u8],
    ) -> Result<()> {
        let mut sessions = self.sessions.lock().map_err(|_| denied())?;
        let record = sessions.get_mut(session).ok_or_else(denied)?;
        if record.revoked || nonce != record.nonce.as_slice() || revision != record.revision {
            return Err(denied());
        }
        let capability = GatewayCapability::try_from(capability)?;
        let channel = record.gateway.open(session, &capability)?;
        channel.require_active(&mut record.gateway)
    }
}

impl Default for ProviderSessionGateway {
    fn default() -> Self {
        Self::new()
    }
}

impl SessionGateway for ProviderSessionGateway {
    fn issue(&self, session: &MicroVmSessionId, nonce: &[u8], revision: u64) -> Result<Vec<u8>> {
        let nonce: [u8; SESSION_NONCE_BYTES] = nonce.try_into().map_err(|_| denied())?;
        if revision == 0 {
            return Err(denied());
        }
        let mut sessions = self.sessions.lock().map_err(|_| denied())?;
        if sessions.contains_key(session) {
            return Err(denied());
        }
        let (mut gateway, capability) = Gateway::new(session.clone())?;
        let _channel = gateway.open(session, &capability)?;
        let bytes = capability.as_bytes().to_vec();
        sessions.insert(
            session.clone(),
            SessionCapability { gateway, nonce, revision, revoked: false },
        );
        Ok(bytes)
    }

    fn revoke(&self, session: &MicroVmSessionId) -> Result<()> {
        let mut sessions = self.sessions.lock().map_err(|_| denied())?;
        let record = sessions.get_mut(session).ok_or_else(denied)?;
        if record.revoked {
            return Err(denied());
        }
        record.gateway.revoke();
        record.revoked = true;
        Ok(())
    }
}

fn denied() -> Error {
    Error::MicroVmRefused { stage: MicroVmStage::Egress, reason: MicroVmRefusal::EgressDenied }
}
