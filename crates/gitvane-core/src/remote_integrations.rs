use shared_types::RemoteEntry;
use shared_types::provider::{ProviderAccount, ProviderKind};
use url::Url;

const GITHUB_HOST: &str = "github.com";
const GITHUB_SUBDOMAIN_SUFFIX: &str = ".github.com";
const GITLAB_HOST: &str = "gitlab.com";
const SSH_SCHEME: &str = "ssh";
const NETWORK_SCHEMES: [&str; 4] = [SSH_SCHEME, "https", "http", "git"];
const WEB_SCHEMES: [&str; 2] = ["https", "http"];
const SCHEME_SEPARATOR: &str = "://";
const USER_SEPARATOR: char = '@';
const PATH_SEPARATOR: char = '/';
const SCP_SEPARATOR: char = ':';

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteIntegrationStatus {
    Unknown,
    Unchecked(ProviderKind),
    NotConnected(ProviderKind),
    Connected { kind: ProviderKind, logins: Vec<String> },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteIntegration {
    pub name: String,
    pub status: RemoteIntegrationStatus,
}

fn scp_parts(remote: &str) -> Option<(&str, &str)> {
    if remote.contains(SCHEME_SEPARATOR) {
        return None;
    }
    let (origin, path) = remote.split_once(SCP_SEPARATOR)?;
    if origin.contains(PATH_SEPARATOR) || path.is_empty() {
        return None;
    }
    let host = origin.rsplit(USER_SEPARATOR).next()?;
    (!host.is_empty()).then_some((host, path))
}

fn host_of(remote: &str) -> Option<String> {
    if let Some((host, _)) = scp_parts(remote) {
        return Some(host.to_lowercase());
    }
    let url = Url::parse(remote).ok()?;
    NETWORK_SCHEMES.contains(&url.scheme()).then_some(())?;
    url.host_str().map(str::to_lowercase)
}

fn classify(host: &str) -> Option<ProviderKind> {
    if host == GITHUB_HOST || host.ends_with(GITHUB_SUBDOMAIN_SUFFIX) {
        Some(ProviderKind::GitHub)
    } else if host == GITLAB_HOST {
        Some(ProviderKind::GitLab)
    } else {
        None
    }
}

fn matches_web_origin(remote: &str, web_origin: &str) -> bool {
    let Ok(origin) = Url::parse(web_origin) else {
        return false;
    };
    if !WEB_SCHEMES.contains(&origin.scheme()) {
        return false;
    }
    let origin_host = origin.host_str().map(str::to_lowercase);
    if let Some((host, _)) = scp_parts(remote) {
        return origin_host.as_deref() == Some(host.to_lowercase().as_str());
    }
    let Ok(url) = Url::parse(remote) else {
        return false;
    };
    let same_host = url.host_str().map(str::to_lowercase) == origin_host;
    if !same_host || !NETWORK_SCHEMES.contains(&url.scheme()) {
        return false;
    }
    url.scheme() == SSH_SCHEME || url.port() == origin.port()
}

fn status_of(
    remote: &RemoteEntry,
    accounts: Option<&[ProviderAccount]>,
) -> RemoteIntegrationStatus {
    let Some(host) = host_of(&remote.sanitized_url) else {
        return RemoteIntegrationStatus::Unknown;
    };
    let classified = classify(&host);
    let matching: Vec<&ProviderAccount> = accounts
        .into_iter()
        .flatten()
        .filter(|account| classified.is_none_or(|kind| kind == account.kind))
        .filter(|account| matches_web_origin(&remote.sanitized_url, &account.web_origin))
        .collect();
    let kind = classified.or_else(|| matching.first().map(|account| account.kind));
    match (kind, accounts) {
        (None, _) => RemoteIntegrationStatus::Unknown,
        (Some(kind), None) => RemoteIntegrationStatus::Unchecked(kind),
        (Some(kind), Some(_)) if matching.is_empty() => RemoteIntegrationStatus::NotConnected(kind),
        (Some(kind), Some(_)) => RemoteIntegrationStatus::Connected {
            kind,
            logins: matching.iter().map(|account| account.login.clone()).collect(),
        },
    }
}

pub fn remote_integrations(
    remotes: &[RemoteEntry],
    accounts: Option<&[ProviderAccount]>,
) -> Vec<RemoteIntegration> {
    remotes
        .iter()
        .map(|remote| RemoteIntegration {
            name: remote.name.clone(),
            status: status_of(remote, accounts),
        })
        .collect()
}
