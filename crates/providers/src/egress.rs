use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use reqwest::Url;
use shared_errors::{Error, MicroVmRefusal, MicroVmSessionId, MicroVmStage, Result};
use shared_types::microvm::MAX_EGRESS_HOST_BYTES;

const NONCE_BYTES: usize = 32;
const HTTPS_PORT: u16 = 443;
const MAX_DNS_LABEL_BYTES: usize = 63;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EgressMethod {
    Get,
    Post,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EgressRefusal {
    WrongSession,
    WrongNonce,
    InvalidRequest,
    HostNotAllowed,
    AddressForbidden,
    ResolutionChanged,
    RedirectNotAllowed,
    Revoked,
    WrongCapability,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EgressDecision {
    Allowed,
    Refused(EgressRefusal),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EgressEvent {
    pub session: MicroVmSessionId,
    pub decision: EgressDecision,
}

#[derive(Clone, PartialEq, Eq)]
pub struct EgressNonce([u8; NONCE_BYTES]);

#[derive(Clone, PartialEq, Eq)]
pub struct GatewayCapability([u8; NONCE_BYTES]);

pub struct AllowedHost {
    host: String,
    methods: Vec<EgressMethod>,
}

impl AllowedHost {
    pub fn new(host: &str, methods: Vec<EgressMethod>) -> Result<Self> {
        if !valid_host(host) || host.parse::<IpAddr>().is_ok() || methods.is_empty() {
            return Err(refused());
        }
        Ok(Self { host: host.to_owned(), methods })
    }
}

pub struct EgressPolicy {
    hosts: Vec<AllowedHost>,
}

impl EgressPolicy {
    pub fn new(hosts: Vec<AllowedHost>) -> Self {
        Self { hosts }
    }
}

pub struct EgressRequest {
    pub url: String,
    pub method: EgressMethod,
}

pub trait Resolver {
    fn resolve(&self, host: &str) -> Result<Vec<IpAddr>>;
}

pub trait Connector {
    type Connection;

    fn connect(&self, destination: SocketAddr, tls_host: &str) -> Result<Self::Connection>;
}

pub struct PinnedDestination {
    session: MicroVmSessionId,
    nonce: EgressNonce,
    host: String,
    address: IpAddr,
    answers: Vec<IpAddr>,
}

impl PinnedDestination {
    fn address(&self) -> SocketAddr {
        SocketAddr::new(self.address, HTTPS_PORT)
    }

    pub fn tls_host(&self) -> &str {
        &self.host
    }
}

pub struct EgressProxy {
    session: MicroVmSessionId,
    nonce: EgressNonce,
    policy: EgressPolicy,
    events: Vec<EgressEvent>,
}

impl EgressProxy {
    pub fn new(session: MicroVmSessionId, policy: EgressPolicy) -> Result<(Self, EgressNonce)> {
        let mut bytes = [0; NONCE_BYTES];
        getrandom::fill(&mut bytes).map_err(|_| refused())?;
        let nonce = EgressNonce(bytes);
        Ok((Self { session, nonce: nonce.clone(), policy, events: Vec::new() }, nonce))
    }

    pub fn events(&self) -> &[EgressEvent] {
        &self.events
    }

    pub fn authorize(
        &mut self,
        session: &MicroVmSessionId,
        nonce: &EgressNonce,
        request: &EgressRequest,
        resolver: &impl Resolver,
    ) -> Result<PinnedDestination> {
        let result = self.authorize_checked(session, nonce, request, resolver, false);
        self.record(&result);
        result.map_err(|_| refused())
    }

    pub fn authorize_redirect(
        &mut self,
        session: &MicroVmSessionId,
        nonce: &EgressNonce,
        request: &EgressRequest,
        resolver: &impl Resolver,
    ) -> Result<PinnedDestination> {
        let result = self.authorize_checked(session, nonce, request, resolver, true);
        self.record(&result);
        result.map_err(|_| refused())
    }

    pub fn connect<C: Connector>(
        &mut self,
        pinned: &PinnedDestination,
        resolver: &impl Resolver,
        connector: &C,
    ) -> Result<C::Connection> {
        let result = self.connect_checked(pinned, resolver);
        self.record(&result);
        let address = result.map_err(|_| refused())?;
        connector.connect(address, pinned.tls_host())
    }

    fn authorize_checked(
        &self,
        session: &MicroVmSessionId,
        nonce: &EgressNonce,
        request: &EgressRequest,
        resolver: &impl Resolver,
        redirect: bool,
    ) -> std::result::Result<PinnedDestination, EgressRefusal> {
        self.check_identity(session, nonce)?;
        let url = Url::parse(&request.url).map_err(|_| EgressRefusal::InvalidRequest)?;
        if url.scheme() != "https"
            || !url.username().is_empty()
            || url.password().is_some()
            || url.port().is_some()
            || url.fragment().is_some()
        {
            return Err(EgressRefusal::InvalidRequest);
        }
        let host = match url.host_str() {
            Some(host) if valid_host(host) && host.parse::<IpAddr>().is_err() => host,
            _ => return Err(EgressRefusal::InvalidRequest),
        };
        if !self
            .policy
            .hosts
            .iter()
            .any(|allowed| allowed.host == host && allowed.methods.contains(&request.method))
        {
            return Err(if redirect {
                EgressRefusal::RedirectNotAllowed
            } else {
                EgressRefusal::HostNotAllowed
            });
        }
        let answers = resolver.resolve(host).map_err(|_| EgressRefusal::AddressForbidden)?;
        if answers.is_empty() || answers.iter().any(|address| forbidden(*address)) {
            return Err(EgressRefusal::AddressForbidden);
        }
        let address = answers[0];
        Ok(PinnedDestination {
            session: session.clone(),
            nonce: nonce.clone(),
            host: host.to_owned(),
            address,
            answers,
        })
    }

    fn connect_checked(
        &self,
        pinned: &PinnedDestination,
        resolver: &impl Resolver,
    ) -> std::result::Result<SocketAddr, EgressRefusal> {
        self.check_identity(&pinned.session, &pinned.nonce)?;
        let mut current =
            resolver.resolve(&pinned.host).map_err(|_| EgressRefusal::ResolutionChanged)?;
        if current.is_empty() || current.iter().any(|address| forbidden(*address)) {
            return Err(EgressRefusal::AddressForbidden);
        }
        let mut approved = pinned.answers.clone();
        current.sort_unstable();
        approved.sort_unstable();
        if current != approved {
            return Err(EgressRefusal::ResolutionChanged);
        }
        Ok(pinned.address())
    }

    fn check_identity(
        &self,
        session: &MicroVmSessionId,
        nonce: &EgressNonce,
    ) -> std::result::Result<(), EgressRefusal> {
        if session != &self.session {
            return Err(EgressRefusal::WrongSession);
        }
        if nonce != &self.nonce {
            return Err(EgressRefusal::WrongNonce);
        }
        Ok(())
    }

    fn record<T>(&mut self, decision: &std::result::Result<T, EgressRefusal>) {
        self.events.push(EgressEvent {
            session: self.session.clone(),
            decision: match decision {
                Ok(_) => EgressDecision::Allowed,
                Err(reason) => EgressDecision::Refused(reason.clone()),
            },
        });
    }
}

pub struct Gateway {
    session: MicroVmSessionId,
    capability: GatewayCapability,
    active: Arc<AtomicBool>,
    events: Vec<EgressEvent>,
}

pub struct Channel {
    session: MicroVmSessionId,
    active: Arc<AtomicBool>,
}

impl Channel {
    pub fn session(&self) -> &MicroVmSessionId {
        &self.session
    }

    pub fn require_active(&self) -> Result<()> {
        if !self.active.load(Ordering::Acquire) {
            return Err(refused());
        }
        Ok(())
    }
}

impl Gateway {
    pub fn new(session: MicroVmSessionId) -> Result<(Self, GatewayCapability)> {
        let mut bytes = [0; NONCE_BYTES];
        getrandom::fill(&mut bytes).map_err(|_| refused())?;
        let capability = GatewayCapability(bytes);
        Ok((
            Self {
                session,
                capability: capability.clone(),
                active: Arc::new(AtomicBool::new(true)),
                events: Vec::new(),
            },
            capability,
        ))
    }

    pub fn events(&self) -> &[EgressEvent] {
        &self.events
    }

    pub fn open(
        &mut self,
        session: &MicroVmSessionId,
        capability: &GatewayCapability,
    ) -> Result<Channel> {
        let result = if !self.active.load(Ordering::Acquire) {
            Err(EgressRefusal::Revoked)
        } else if session != &self.session {
            Err(EgressRefusal::WrongSession)
        } else if capability != &self.capability {
            Err(EgressRefusal::WrongCapability)
        } else {
            Ok(Channel { session: self.session.clone(), active: Arc::clone(&self.active) })
        };
        self.events.push(EgressEvent {
            session: self.session.clone(),
            decision: match &result {
                Ok(_) => EgressDecision::Allowed,
                Err(reason) => EgressDecision::Refused(reason.clone()),
            },
        });
        result.map_err(|_| refused())
    }

    pub fn revoke(&mut self) {
        self.active.store(false, Ordering::Release);
        self.events.push(EgressEvent {
            session: self.session.clone(),
            decision: EgressDecision::Refused(EgressRefusal::Revoked),
        });
    }
}

fn refused() -> Error {
    Error::MicroVmRefused { stage: MicroVmStage::Egress, reason: MicroVmRefusal::EgressDenied }
}

fn valid_host(host: &str) -> bool {
    !host.is_empty()
        && host.len() <= MAX_EGRESS_HOST_BYTES
        && host.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= MAX_DNS_LABEL_BYTES
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        })
}

fn forbidden(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(ip) => forbidden_v4(ip),
        IpAddr::V6(ip) => {
            if let Some(mapped) = ip.to_ipv4_mapped() {
                return forbidden_v4(mapped);
            }
            let first = ip.segments()[0];
            ip.is_loopback()
                || ip.is_unspecified()
                || ip.is_multicast()
                || first & 0xfe00 == 0xfc00
                || first & 0xffc0 == 0xfe80
        }
    }
}

fn forbidden_v4(ip: Ipv4Addr) -> bool {
    let octets = ip.octets();
    ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_multicast()
        || ip.is_unspecified()
        || (octets[0] == 100 && octets[1] & 0xc0 == 0x40)
        || octets[0] == 0
        || ip == Ipv4Addr::BROADCAST
}
