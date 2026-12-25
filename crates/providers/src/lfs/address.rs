use std::collections::BTreeSet;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;

use git_engine::{LfsHop, LfsServer, lfs_origin};
use reqwest::Url;
use shared_errors::{Error, LfsDownloadRefusal, Result, is_private_network};
use tokio::sync::OnceCell;

use super::{DNS_TIMEOUT, refusal};
use crate::egress::forbidden;

const SHARED_NETWORK: Ipv4Addr = Ipv4Addr::new(100, 64, 0, 0);
const SHARED_NETWORK_BITS: u32 = 10;
const TRANSLATED_PREFIX: [u16; 6] = [0x64, 0xff9b, 0, 0, 0, 0];
const METADATA_ADDRESSES: [IpAddr; 3] = [
    IpAddr::V4(Ipv4Addr::new(100, 100, 100, 200)),
    IpAddr::V4(Ipv4Addr::new(168, 63, 129, 16)),
    IpAddr::V6(Ipv6Addr::new(0xfd00, 0xec2, 0, 0, 0, 0, 0, 0x254)),
];
const IPV6_BRACKETS: [char; 2] = ['[', ']'];
const LOOKUP_ENDED: &str = "the lookup of the repository's server ended unexpectedly";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum AddressClass {
    Public,
    Loopback,
    Private,
    Shared,
    Reserved,
    Never,
}

pub fn address_class(address: IpAddr) -> AddressClass {
    let address = carried(address);
    let is_link_local = match address {
        IpAddr::V4(ip) => ip.is_link_local() || ip.is_broadcast(),
        IpAddr::V6(ip) => ip.is_unicast_link_local(),
    };
    if is_link_local
        || address.is_unspecified()
        || address.is_multicast()
        || METADATA_ADDRESSES.contains(&address)
    {
        AddressClass::Never
    } else if address.is_loopback() {
        AddressClass::Loopback
    } else if is_private_network(address) {
        AddressClass::Private
    } else if is_shared(address) {
        AddressClass::Shared
    } else if forbidden(address) {
        AddressClass::Reserved
    } else {
        AddressClass::Public
    }
}

fn carried(address: IpAddr) -> IpAddr {
    match address.to_canonical() {
        IpAddr::V6(ip) if ip.segments().starts_with(&TRANSLATED_PREFIX) => {
            let [.., a, b, c, d] = ip.octets();
            IpAddr::V4(Ipv4Addr::new(a, b, c, d))
        }
        address => address,
    }
}

fn is_shared(address: IpAddr) -> bool {
    let mask = u32::MAX << (u32::BITS - SHARED_NETWORK_BITS);
    matches!(address, IpAddr::V4(ip) if u32::from(ip) & mask == u32::from(SHARED_NETWORK))
}

pub fn allowed_addresses(
    addresses: &[SocketAddr],
    is_own_server: bool,
    trusted: &BTreeSet<AddressClass>,
) -> Vec<SocketAddr> {
    let is_allowed = |address: &&SocketAddr| match address_class(address.ip()) {
        AddressClass::Never => false,
        AddressClass::Public => true,
        class => is_own_server || trusted.contains(&class),
    };
    addresses.iter().filter(is_allowed).copied().collect()
}

pub fn askable_addresses(
    addresses: &[SocketAddr],
    trusted: &BTreeSet<AddressClass>,
) -> Vec<SocketAddr> {
    let is_askable = |address: &&SocketAddr| match address_class(address.ip()) {
        AddressClass::Never | AddressClass::Public => false,
        class => class == AddressClass::Private || trusted.contains(&class),
    };
    addresses.iter().filter(is_askable).copied().collect()
}

pub fn trusted_class(addresses: &[SocketAddr]) -> Option<AddressClass> {
    let classes: BTreeSet<_> =
        addresses.iter().map(|address| address_class(address.ip())).collect();
    match classes.into_iter().collect::<Vec<_>>().as_slice() {
        [only] => Some(*only),
        _ => None,
    }
}

struct Known {
    hosts: BTreeSet<String>,
    trusted: BTreeSet<AddressClass>,
}

pub(super) struct AddressPolicy {
    server: Arc<LfsServer>,
    known: OnceCell<Known>,
}

impl AddressPolicy {
    pub(super) fn new(server: Arc<LfsServer>) -> Self {
        Self { server, known: OnceCell::new() }
    }

    pub(super) async fn checked(&self, url: &Url, hop: LfsHop) -> Result<Vec<SocketAddr>> {
        let invalid = || refusal(url.as_str(), LfsDownloadRefusal::EndpointInvalid);
        let host = url.host_str().ok_or_else(invalid)?;
        let port = url.port_or_known_default().ok_or_else(invalid)?;
        let addresses = resolved(host, port).await?;
        let is_public = |address: &SocketAddr| address_class(address.ip()) == AddressClass::Public;
        if addresses.iter().all(is_public) {
            return Ok(addresses);
        }
        let none = BTreeSet::new();
        if self.server.is_own(url) {
            let allowed = allowed_addresses(&addresses, true, &none);
            return if allowed.is_empty() { Err(not_allowed(host)) } else { Ok(allowed) };
        }
        let is_repository_server = !self.server.may_sign_in()
            && self.server.address().is_some_and(|named| named.url().origin() == url.origin());
        let known = self.known().await?;
        let of_this_host = if known.hosts.contains(&plain(host)) { &known.trusted } else { &none };
        let allowed = allowed_addresses(&addresses, false, of_this_host);
        if !allowed.is_empty() {
            return Ok(allowed);
        }
        let askable = askable_addresses(&addresses, &known.trusted);
        let is_asked = self.server.may_sign_in() || is_repository_server;
        if askable.is_empty() || hop == LfsHop::Redirected || !is_asked {
            return Err(not_allowed(host));
        }
        if self.server.is_permitted_storage(url) {
            return Ok(askable);
        }
        let reason = if is_repository_server {
            LfsDownloadRefusal::RepositoryServerInside
        } else {
            LfsDownloadRefusal::StorageNeedsConsent
        };
        Err(refusal(&lfs_origin(url), reason))
    }

    async fn known(&self) -> Result<&Known> {
        self.known
            .get_or_try_init(|| async {
                let server = Arc::clone(&self.server);
                let hosts = tokio::task::spawn_blocking(move || server.trusted_hosts())
                    .await
                    .map_err(|_| Error::Ipc { detail: LOOKUP_ENDED.to_owned() })??;
                let mut trusted = BTreeSet::new();
                for name in &hosts {
                    trusted.extend(trusted_class(&resolved(name, 0).await?));
                }
                let mut own = BTreeSet::new();
                if self.server.may_sign_in() {
                    let named = self.server.address().and_then(|address| address.url().host_str());
                    own.extend(hosts.iter().map(String::as_str).chain(named).map(plain));
                }
                Ok(Known { hosts: own, trusted })
            })
            .await
    }
}

fn plain(host: &str) -> String {
    host.trim_matches(IPV6_BRACKETS).to_ascii_lowercase()
}

fn not_allowed(host: &str) -> Error {
    refusal(host, LfsDownloadRefusal::AddressNotAllowed)
}

async fn resolved(host: &str, port: u16) -> Result<Vec<SocketAddr>> {
    if let Ok(address) = host.trim_matches(IPV6_BRACKETS).parse::<IpAddr>() {
        return Ok(vec![(address, port).into()]);
    }
    let looked_up = tokio::time::timeout(DNS_TIMEOUT, tokio::net::lookup_host((host, port)))
        .await
        .map_err(|_| refusal(host, LfsDownloadRefusal::TimedOut))?;
    match looked_up {
        Ok(addresses) => Ok(addresses.collect()),
        Err(error) => {
            tracing::debug!(%error, host, "only a proxy can reach this Git LFS host");
            Ok(Vec::new())
        }
    }
}
