use std::collections::BTreeSet;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;

use git_engine::LfsServer;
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

pub fn trusted_class(addresses: &[SocketAddr]) -> Option<AddressClass> {
    let classes: BTreeSet<_> =
        addresses.iter().map(|address| address_class(address.ip())).collect();
    match classes.into_iter().collect::<Vec<_>>().as_slice() {
        [only] => Some(*only),
        _ => None,
    }
}

pub(super) struct AddressPolicy {
    server: Arc<LfsServer>,
    trusted: OnceCell<BTreeSet<AddressClass>>,
}

impl AddressPolicy {
    pub(super) fn new(server: Arc<LfsServer>) -> Self {
        Self { server, trusted: OnceCell::new() }
    }

    pub(super) async fn checked(&self, url: &Url) -> Result<Vec<SocketAddr>> {
        let invalid = || refusal(url.as_str(), LfsDownloadRefusal::EndpointInvalid);
        let host = url.host_str().ok_or_else(invalid)?;
        let port = url.port_or_known_default().ok_or_else(invalid)?;
        let addresses = resolved(host, port).await?;
        let is_public = |address: &SocketAddr| address_class(address.ip()) == AddressClass::Public;
        if addresses.iter().all(is_public) {
            return Ok(addresses);
        }
        let is_own = self.server.is_own(url);
        let allowed = if is_own {
            allowed_addresses(&addresses, true, &BTreeSet::new())
        } else {
            allowed_addresses(&addresses, false, self.trusted().await?)
        };
        if allowed.is_empty() {
            return Err(refusal(host, LfsDownloadRefusal::AddressNotAllowed));
        }
        Ok(allowed)
    }

    async fn trusted(&self) -> Result<&BTreeSet<AddressClass>> {
        self.trusted
            .get_or_try_init(|| async {
                let server = Arc::clone(&self.server);
                let hosts = tokio::task::spawn_blocking(move || server.trusted_hosts())
                    .await
                    .map_err(|_| Error::Ipc { detail: LOOKUP_ENDED.to_owned() })??;
                let mut trusted = BTreeSet::new();
                for name in hosts {
                    trusted.extend(trusted_class(&resolved(&name, 0).await?));
                }
                Ok(trusted)
            })
            .await
    }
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
