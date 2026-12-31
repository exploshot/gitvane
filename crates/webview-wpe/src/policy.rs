use std::net::{Ipv4Addr, SocketAddrV4};
use std::num::NonZeroU16;
use std::os::fd::OwnedFd;

use rustix::net::{AddressFamily, SocketFlags, SocketType, bind, getsockname, socket_with};
use webview_wire::PageRoute;

use crate::error::{Result, protocol_error, system_error};

pub const EMPTY_PAGE: &str = "about:blank";
const EMPTY_FRAME: &str = "about:srcdoc";
const URL_PORT_ENDS: [char; 3] = ['/', '?', '#'];
const SHOWN_DISPOSITION: &str = "inline";
const DISPOSITION_PARAMETERS: char = ';';

pub const REFUSED_FEATURES: [&str; 5] = [
    "WebTransport",
    "LinkDNSPrefetch",
    "LinkPreconnect",
    "LinkPreconnectEarlyHints",
    "ServiceWorkers",
];

pub fn network_rules(port: NonZeroU16) -> String {
    format!(
        r#"[
{{"trigger":{{"url-filter":".*"}},"action":{{"type":"block"}}}},
{{"trigger":{{"url-filter":"^http://127\\.0\\.0\\.1:{port}/"}},"action":{{"type":"ignore-previous-rules"}}}},
{{"trigger":{{"url-filter":"^ws://127\\.0\\.0\\.1:{port}/"}},"action":{{"type":"ignore-previous-rules"}}}},
{{"trigger":{{"url-filter":"^blob:http://127\\.0\\.0\\.1:{port}/"}},"action":{{"type":"ignore-previous-rules"}}}},
{{"trigger":{{"url-filter":"^data:"}},"action":{{"type":"ignore-previous-rules"}}}},
{{"trigger":{{"url-filter":"^about:"}},"action":{{"type":"ignore-previous-rules"}}}}
]"#
    )
}

pub fn direct_host(port: NonZeroU16) -> String {
    format!("{}:{port}", Ipv4Addr::LOCALHOST)
}

pub fn page_origin(port: NonZeroU16) -> String {
    format!("http://{}", direct_host(port))
}

pub fn page_url(port: NonZeroU16, route: &PageRoute) -> String {
    format!("{}{}", page_origin(port), route.as_str())
}

pub fn is_own_page(port: NonZeroU16, url: &str) -> bool {
    url.strip_prefix(&page_origin(port))
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(URL_PORT_ENDS))
}

// the route the page actually committed to, not the route the
// app last asked for, so a restart or a later "open this route" is accurate
// after the page navigated to it on its own (an in-page link).
pub fn page_route(port: NonZeroU16, url: &str) -> Result<PageRoute> {
    let rest = url
        .strip_prefix(&page_origin(port))
        .ok_or_else(|| protocol_error("the committed page left its own origin"))?;
    let full = if rest.is_empty() { "/".to_owned() } else { rest.to_owned() };
    // an over-long address must not end the helper; drop
    // the query and fragment, then fall back to "/", rather than refuse.
    PageRoute::try_from(full).or_else(|_| trimmed_route(rest))
}

fn trimmed_route(rest: &str) -> Result<PageRoute> {
    let path = match rest.find(['?', '#']) {
        Some(end) => &rest[..end],
        None => rest,
    };
    PageRoute::try_from(path.to_owned()).or_else(|_| PageRoute::try_from("/".to_owned()))
}

pub fn may_navigate(port: NonZeroU16, url: &str) -> bool {
    is_own_page(port, url) || url == EMPTY_PAGE || url == EMPTY_FRAME
}

pub fn is_shown_in_page(disposition: Option<&str>) -> bool {
    disposition.is_none_or(|header| {
        header
            .split(DISPOSITION_PARAMETERS)
            .next()
            .is_some_and(|kind| kind.trim().eq_ignore_ascii_case(SHOWN_DISPOSITION))
    })
}

pub struct DeadProxy {
    address: SocketAddrV4,
    _reserved: OwnedFd,
}

impl DeadProxy {
    pub fn reserve() -> Result<Self> {
        let what = "reserving the dead proxy";
        let socket =
            socket_with(AddressFamily::INET, SocketType::STREAM, SocketFlags::CLOEXEC, None)
                .map_err(system_error(what))?;
        bind(&socket, &SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0)).map_err(system_error(what))?;
        let address =
            getsockname(&socket).and_then(SocketAddrV4::try_from).map_err(system_error(what))?;
        Ok(Self { address, _reserved: socket })
    }

    pub fn uri(&self) -> String {
        format!("http://{}", self.address)
    }
}
