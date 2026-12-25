use std::net::IpAddr;

use crate::TransportCause;

const MULTICAST_DNS_SUFFIX: &str = ".local";
const LOCAL_NETWORK_HINT: &str = "; if the server is in your local network, macOS may be blocking \
                                  GitVane, see System Settings > Privacy & Security > Local Network";

pub fn is_private_network(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(ip) => ip.is_private(),
        IpAddr::V6(ip) => match ip.to_ipv4() {
            Some(ip) => ip.is_private(),
            None => ip.is_unique_local(),
        },
    }
}

fn is_link_local(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(ip) => ip.is_link_local(),
        IpAddr::V6(ip) => ip.is_unicast_link_local(),
    }
}

fn is_local_network_host(host: &str) -> bool {
    let host = host.trim_start_matches('[').trim_end_matches(']').trim_end_matches('.');
    host.parse::<IpAddr>()
        .is_ok_and(|address| is_private_network(address) || is_link_local(address))
        || host.to_ascii_lowercase().ends_with(MULTICAST_DNS_SUFFIX)
}

pub fn local_network_may_block(host: &str, cause: TransportCause) -> bool {
    cfg!(target_os = "macos")
        && matches!(
            cause,
            TransportCause::Dns | TransportCause::Unreachable | TransportCause::TimedOut
        )
        && is_local_network_host(host)
}

pub fn local_network_hint(host: &str, cause: TransportCause) -> &'static str {
    if local_network_may_block(host, cause) { LOCAL_NETWORK_HINT } else { "" }
}
