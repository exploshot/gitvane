use std::net::IpAddr;

use serde::{Deserialize, Serialize};
use shared_errors::{Error, LoreRefusal, Result};
use url::Url;

use crate::refused;

const PROTECTED_SCHEME: &str = "lores";
const OPEN_SCHEME: &str = "lore";
const SCHEMES: [&str; 2] = [PROTECTED_SCHEME, OPEN_SCHEME];
const PROTECTED_SIGN_IN_SCHEME: &str = "ucs-auth";
const PROTECTED_SCHEME_END: char = 's';
const DEFAULT_PORT: u16 = 41337;
const NAMED_BY: &str = " \u{2192} ";
const LOCAL_HOST: &str = "localhost";
const IPV6_BRACKETS: [char; 2] = ['[', ']'];
const TOKEN_PARTS: usize = 3;
const MAX_TOKEN_BYTES: usize = 16 * 1024;
const NOT_A_TOKEN: &str = "this text is not a sign-in token";
const NOT_AN_ADDRESS: &str = "a Lore address starts with lores:// or lore:// and names a server";

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoreToken(String);

impl LoreToken {
    pub fn parse(text: &str) -> Result<Self> {
        let text = text.trim();
        let parts = text.split('.').filter(|part| !part.is_empty()).count();
        let is_plain = |byte: u8| byte.is_ascii_alphanumeric() || b"-_.=".contains(&byte);
        if parts != TOKEN_PARTS || text.len() > MAX_TOKEN_BYTES || !text.bytes().all(is_plain) {
            return Err(refused(LoreRefusal::NotSignedIn, NOT_A_TOKEN));
        }
        Ok(Self(text.to_owned()))
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for LoreToken {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("[REDACTED]")
    }
}

impl Drop for LoreToken {
    fn drop(&mut self) {
        let mut bytes = std::mem::take(&mut self.0).into_bytes();
        bytes.fill(0);
        std::hint::black_box(&mut bytes);
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoreAddress {
    url: String,
    host: String,
    repository: String,
    takes_a_token: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoreHostQuestion {
    pub host: String,
    pub named_by: Option<String>,
}

impl LoreHostQuestion {
    pub fn asked_by(error: &Error) -> Option<Self> {
        let Error::Lore { refusal: LoreRefusal::HostNotConfirmed, detail } = error else {
            return None;
        };
        Some(match detail.split_once(NAMED_BY) {
            Some((server, host)) => {
                Self { host: host.to_owned(), named_by: Some(server.to_owned()) }
            }
            None => Self { host: detail.clone(), named_by: None },
        })
    }
}

impl LoreAddress {
    pub fn is_named_by(text: &str) -> bool {
        let scheme = text.trim().split_once("://").map(|(scheme, _)| scheme);
        scheme.is_some_and(|scheme| SCHEMES.iter().any(|known| known.eq_ignore_ascii_case(scheme)))
    }

    pub fn parse(text: &str) -> Result<Self> {
        let invalid = || refused(LoreRefusal::NoServer, NOT_AN_ADDRESS);
        let url = Url::parse(text.trim()).map_err(|_| invalid())?;
        let host = url.host_str().filter(|host| !host.is_empty()).ok_or_else(invalid)?;
        let (host, name) = (host.to_ascii_lowercase(), name_of(host, &url)?);
        let is_plain = url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none();
        if !SCHEMES.contains(&url.scheme()) || !is_plain {
            return Err(invalid());
        }
        let port = url.port().map(|port| format!(":{port}")).into_iter().collect::<String>();
        Ok(Self {
            url: format!("{}://{host}{port}", url.scheme()),
            takes_a_token: url.scheme() == PROTECTED_SCHEME || is_this_computer(&host),
            host: name,
            repository: url.path().trim_matches('/').to_owned(),
        })
    }

    pub fn url(&self) -> &str {
        &self.url
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    pub fn repository(&self) -> &str {
        &self.repository
    }

    pub fn takes_a_token(&self) -> bool {
        self.takes_a_token
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoreServer {
    pub url: String,
    pub confirmed: Vec<String>,
    pub token: Option<LoreToken>,
}

impl LoreServer {
    pub fn checked(&self) -> Result<LoreAddress> {
        let address = LoreAddress::parse(&self.url)?;
        self.require_confirmed(address.host(), || address.host().to_owned())?;
        if self.token.is_some() && !address.takes_a_token() {
            return Err(refused(LoreRefusal::UnprotectedAddress, address.url()));
        }
        Ok(address)
    }

    pub fn require_named(&self, url: &str, signs_in: bool) -> Result<()> {
        let parsed = Url::parse(url)
            .map_err(|error| refused(LoreRefusal::Failed, format!("{url}: {error}")))?;
        let Some(host) = parsed.host_str().filter(|host| !host.is_empty()) else {
            return Err(refused(LoreRefusal::Failed, url));
        };
        let (name, server) = (name_of(host, &parsed)?, LoreAddress::parse(&self.url)?);
        self.require_confirmed(&name, || format!("{}{NAMED_BY}{name}", server.host()))?;
        let is_protected = parsed.scheme().ends_with(PROTECTED_SCHEME_END)
            || (signs_in && parsed.scheme() == PROTECTED_SIGN_IN_SCHEME)
            || is_this_computer(host);
        if self.token.is_some() && !is_protected {
            return Err(refused(LoreRefusal::UnprotectedAddress, url));
        }
        Ok(())
    }

    fn require_confirmed(&self, host: &str, asked: impl FnOnce() -> String) -> Result<()> {
        if self.confirmed.iter().any(|known| known == host) {
            return Ok(());
        }
        Err(refused(LoreRefusal::HostNotConfirmed, asked()))
    }
}

fn plain(host: &str) -> String {
    host.trim_matches(IPV6_BRACKETS).to_ascii_lowercase()
}

fn name_of(host: &str, url: &Url) -> Result<String> {
    if !is_this_computer(host) {
        return Ok(plain(host));
    }
    let port = match url.port_or_known_default() {
        Some(port) => port,
        None if url.scheme() == OPEN_SCHEME => DEFAULT_PORT,
        None => return Err(refused(LoreRefusal::PortNotNamed, url.as_str())),
    };
    Ok(format!("{}:{port}", host.to_ascii_lowercase()))
}

fn is_this_computer(host: &str) -> bool {
    let host = plain(host);
    host == LOCAL_HOST || host.parse::<IpAddr>().is_ok_and(|address| address.is_loopback())
}
