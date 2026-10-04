use std::collections::VecDeque;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use reqwest::Url;
use shared_errors::{Error, MicroVmRefusal, MicroVmSessionId, MicroVmStage, Result};
use shared_types::microvm::MAX_EGRESS_HOST_BYTES;

const NONCE_BYTES: usize = 32;
pub const MAX_EGRESS_EVENTS: usize = 256;
const HTTPS_PORT: u16 = 443;
const MAX_DNS_LABEL_BYTES: usize = 63;
const IPV6_GLOBAL_UNICAST_MASK: u16 = 0xe000;
const IPV6_GLOBAL_UNICAST_PREFIX: u16 = 0x2000;
const IPV6_TRANSITION_PREFIX: u16 = 0x2002;
const IPV6_SPECIAL_PREFIX: u16 = 0x2001;
const IPV6_TEREDO_SUFFIX: u16 = 0;
const IPV6_DOCUMENTATION_SUFFIX: u16 = 0x0db8;
const NON_GLOBAL_V4_NETWORKS: &[(Ipv4Addr, u8)] = &[
    (Ipv4Addr::new(0, 0, 0, 0), 8),
    (Ipv4Addr::new(100, 64, 0, 0), 10),
    (Ipv4Addr::new(192, 0, 0, 0), 24),
    (Ipv4Addr::new(192, 0, 2, 0), 24),
    (Ipv4Addr::new(192, 88, 99, 0), 24),
    (Ipv4Addr::new(198, 18, 0, 0), 15),
    (Ipv4Addr::new(198, 51, 100, 0), 24),
    (Ipv4Addr::new(203, 0, 113, 0), 24),
    (Ipv4Addr::new(240, 0, 0, 0), 4),
];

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
    ConnectFailed,
    Refused(EgressRefusal),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EgressEventOverflow {
    pub dropped: u64,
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

impl GatewayCapability {
    pub fn as_bytes(&self) -> &[u8; NONCE_BYTES] {
        &self.0
    }
}

impl TryFrom<&[u8]> for GatewayCapability {
    type Error = Error;

    fn try_from(bytes: &[u8]) -> Result<Self> {
        let bytes = bytes.try_into().map_err(|_| refused())?;
        Ok(Self(bytes))
    }
}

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

    pub fn host(&self) -> &str {
        &self.host
    }

    pub fn methods(&self) -> &[EgressMethod] {
        &self.methods
    }
}

pub struct EgressPolicy {
    hosts: Vec<AllowedHost>,
}

impl EgressPolicy {
    pub fn new(hosts: Vec<AllowedHost>) -> Self {
        Self { hosts }
    }

    pub fn hosts(&self) -> &[AllowedHost] {
        &self.hosts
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

    fn connect(&self, destination: &PinnedDestination) -> Result<Self::Connection>;
}

pub struct PinnedDestination {
    session: MicroVmSessionId,
    nonce: EgressNonce,
    host: String,
    address: IpAddr,
    answers: Vec<IpAddr>,
}

impl PinnedDestination {
    pub fn address(&self) -> SocketAddr {
        SocketAddr::new(self.address, HTTPS_PORT)
    }

    pub fn tls_host(&self) -> &str {
        &self.host
    }
}

struct EgressEventBuffer {
    events: VecDeque<EgressEvent>,
    overflow: EgressEventOverflow,
}

impl EgressEventBuffer {
    fn new() -> Self {
        Self {
            events: VecDeque::with_capacity(MAX_EGRESS_EVENTS),
            overflow: EgressEventOverflow { dropped: 0 },
        }
    }

    fn push(&mut self, event: EgressEvent) {
        if self.events.len() == MAX_EGRESS_EVENTS {
            let _ = self.events.pop_front();
            self.overflow.dropped += 1;
        }
        self.events.push_back(event);
    }
}

pub struct EgressProxy {
    session: MicroVmSessionId,
    nonce: EgressNonce,
    policy: EgressPolicy,
    events: EgressEventBuffer,
}

impl EgressProxy {
    pub fn new(session: MicroVmSessionId, policy: EgressPolicy) -> Result<(Self, EgressNonce)> {
        let mut bytes = [0; NONCE_BYTES];
        getrandom::fill(&mut bytes).map_err(|_| refused())?;
        let nonce = EgressNonce(bytes);
        Ok((
            Self { session, nonce: nonce.clone(), policy, events: EgressEventBuffer::new() },
            nonce,
        ))
    }

    pub fn events(&self) -> &VecDeque<EgressEvent> {
        &self.events.events
    }

    pub fn event_overflow(&self) -> EgressEventOverflow {
        self.events.overflow
    }

    pub fn authorize(
        &mut self,
        session: &MicroVmSessionId,
        nonce: &EgressNonce,
        request: &EgressRequest,
        resolver: &impl Resolver,
    ) -> Result<PinnedDestination> {
        let result = self.authorize_checked(session, nonce, request, resolver, false);
        if let Err(reason) = &result {
            self.record(EgressDecision::Refused(reason.clone()));
        }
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
        if let Err(reason) = &result {
            self.record(EgressDecision::Refused(reason.clone()));
        }
        result.map_err(|_| refused())
    }

    pub fn connect<C: Connector>(
        &mut self,
        pinned: &PinnedDestination,
        resolver: &impl Resolver,
        connector: &C,
    ) -> Result<C::Connection> {
        if let Err(reason) = self.connect_checked(pinned, resolver) {
            self.record(EgressDecision::Refused(reason));
            return Err(refused());
        }
        let result = connector.connect(pinned);
        self.record(if result.is_ok() {
            EgressDecision::Allowed
        } else {
            EgressDecision::ConnectFailed
        });
        result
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
        let authority = request
            .url
            .strip_prefix("https://")
            .ok_or(EgressRefusal::InvalidRequest)?
            .split(['/', '?', '#'])
            .next()
            .ok_or(EgressRefusal::InvalidRequest)?;
        if authority != host {
            return Err(EgressRefusal::InvalidRequest);
        }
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
    ) -> std::result::Result<(), EgressRefusal> {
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
        Ok(())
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

    fn record(&mut self, decision: EgressDecision) {
        self.events.push(EgressEvent { session: self.session.clone(), decision });
    }
}

pub struct Gateway {
    session: MicroVmSessionId,
    capability: GatewayCapability,
    active: Arc<AtomicBool>,
    events: EgressEventBuffer,
}

pub struct Channel {
    session: MicroVmSessionId,
    active: Arc<AtomicBool>,
}

impl Channel {
    pub fn session(&self) -> &MicroVmSessionId {
        &self.session
    }

    pub fn require_active(&self, gateway: &mut Gateway) -> Result<()> {
        gateway.check_channel(self)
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
                events: EgressEventBuffer::new(),
            },
            capability,
        ))
    }

    pub fn events(&self) -> &VecDeque<EgressEvent> {
        &self.events.events
    }

    pub fn event_overflow(&self) -> EgressEventOverflow {
        self.events.overflow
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

    fn check_channel(&mut self, channel: &Channel) -> Result<()> {
        let result =
            if !Arc::ptr_eq(&self.active, &channel.active) || channel.session != self.session {
                Err(EgressRefusal::WrongSession)
            } else if !self.active.load(Ordering::Acquire) {
                Err(EgressRefusal::Revoked)
            } else {
                Ok(())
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
            if let Some(mapped) = ip.to_ipv4() {
                return forbidden_v4(mapped);
            }
            let segments = ip.segments();
            segments[0] & IPV6_GLOBAL_UNICAST_MASK != IPV6_GLOBAL_UNICAST_PREFIX
                || segments[0] == IPV6_TRANSITION_PREFIX
                || (segments[0] == IPV6_SPECIAL_PREFIX
                    && (segments[1] == IPV6_TEREDO_SUFFIX
                        || segments[1] == IPV6_DOCUMENTATION_SUFFIX))
        }
    }
}

fn forbidden_v4(ip: Ipv4Addr) -> bool {
    ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_multicast()
        || ip.is_unspecified()
        || NON_GLOBAL_V4_NETWORKS.iter().any(|(network, prefix)| {
            let mask = u32::MAX << (u32::BITS - u32::from(*prefix));
            u32::from(ip) & mask == u32::from(*network) & mask
        })
}
