use serde::{Deserialize, Serialize};
use url::{Host, Url};

use crate::preview::PreviewRejection;

pub const MAX_PREVIEW_ADDRESS_BYTES: usize = 2048;
const MAX_VARIABLE_BYTES: usize = 128;
const LOCAL_HOST_NAME: &str = "localhost";
const RESERVED_PREFIXES: &[&str] =
    &["BASH_", "DYLD_", "GIT_", "LD_", "NODE_", "NPM_CONFIG_", "PYTHON"];
const RESERVED_SUFFIXES: &[&str] = &["_CA_BUNDLE", "_CA_CERTS", "_PROXY"];
const RESERVED_NAMES: &[&str] = &[
    "CLASSPATH",
    "DOTNET_STARTUP_HOOKS",
    "ENV",
    "HOME",
    "IFS",
    "JAVA_TOOL_OPTIONS",
    "JDK_JAVA_OPTIONS",
    "PATH",
    "PERL5LIB",
    "PERL5OPT",
    "RUBYLIB",
    "RUBYOPT",
    "SHELL",
    "SSL_CERT_DIR",
    "SSL_CERT_FILE",
    "_JAVA_OPTIONS",
];

pub fn web_address(address: &str) -> Option<Url> {
    if address.len() > MAX_PREVIEW_ADDRESS_BYTES {
        return None;
    }
    let url = Url::parse(address).ok()?;
    let anonymous = url.username().is_empty() && url.password().is_none();
    (anonymous && url.host().is_some()).then_some(url)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PreviewBackend {
    pub address: String,
    pub variable: String,
}

impl PreviewBackend {
    pub fn parse(address: &str, variable: &str) -> Result<Self, PreviewRejection> {
        let url = web_address(address.trim())
            .filter(|url| url.scheme() == "https" || url.scheme() == "http" && local(url))
            .ok_or(PreviewRejection::InvalidBackendAddress)?;
        let variable = variable.trim();
        if !allowed_variable(variable) {
            return Err(PreviewRejection::InvalidBackendVariable);
        }
        Ok(Self {
            address: url.as_str().trim_end_matches('/').to_owned(),
            variable: variable.to_owned(),
        })
    }

    pub fn validate(&self) -> Result<(), PreviewRejection> {
        (Self::parse(&self.address, &self.variable)? == *self)
            .then_some(())
            .ok_or(PreviewRejection::InvalidBackendAddress)
    }
}

fn local(url: &Url) -> bool {
    match url.host() {
        Some(Host::Domain(name)) => name == LOCAL_HOST_NAME,
        Some(Host::Ipv4(address)) => address.is_loopback(),
        Some(Host::Ipv6(address)) => address.is_loopback(),
        None => false,
    }
}

fn allowed_variable(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    name.len() <= MAX_VARIABLE_BYTES
        && name.bytes().next().is_some_and(|byte| byte.is_ascii_alphabetic() || byte == b'_')
        && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        && !RESERVED_NAMES.contains(&upper.as_str())
        && !RESERVED_PREFIXES.iter().any(|prefix| upper.starts_with(prefix))
        && !RESERVED_SUFFIXES.iter().any(|suffix| upper.ends_with(suffix))
}
