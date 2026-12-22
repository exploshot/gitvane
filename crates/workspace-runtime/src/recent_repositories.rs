use std::collections::{HashMap, HashSet};

use shared_errors::{Error, Result};
use shared_types::endpoint::{is_remote_endpoint, percent_decode_component};
use shared_types::recent_repositories::{
    RecentRemoteRepository, RecentRepositoryAvailability, RecentRepositoryEntry,
    RecentRepositoryProfile,
};
use shared_types::remote_protocol::valid_identifier;
use shared_types::{RepositoryEndpoint, RepositoryUnavailableReason, parse_repository_endpoint};

const QUERY_SEPARATOR: char = '?';
const PARAMETER_SEPARATOR: char = '&';
const KEY_VALUE_SEPARATOR: char = '=';
const LABEL_PARAMETER: &str = "label";
const PORT_PARAMETER: &str = "port";
const USER_PARAMETER: &str = "user";
const SSH_CONFIG_PORT: u16 = 0;
const FORM_SPACE: char = '+';
const DECODED_SPACE: &str = " ";
const REMOTE_PATH_WITHOUT_STEM: &str = "remote path names no repository";
const REMOTE_PORT_INVALID: &str = "remote port is not a valid port number";
const REMOTE_PATH_IS_LOCAL: &str = "recent repository is not a remote location";
const SESSION_AUTHORITY_SEPARATOR: char = '-';
const PATH_SEPARATOR: char = '/';
const BARE_REPOSITORY_SUFFIX: &str = ".git";
const RECENT_NOT_LISTED: &str = "repository is not in the recent list";
pub const REMOTE_SESSION_EXPIRED_NAME: &str = "Remote repository";
pub const REMOTE_SESSION_EXPIRED_TEXT: &str =
    "The remote session ended. Reconnect to identify this repository.";

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct RemoteRecentLocation {
    pub host: String,
    pub user: Option<String>,
    pub port: Option<u16>,
    pub remote_path: String,
}

impl RemoteRecentLocation {
    pub fn new(host: &str, user: Option<&str>, port: u16, remote_path: &str) -> Self {
        Self {
            host: host.to_owned(),
            user: user.filter(|user| !user.is_empty()).map(str::to_owned),
            port: (port != SSH_CONFIG_PORT).then_some(port),
            remote_path: remote_path.to_owned(),
        }
    }
}

pub type LiveLocations = HashMap<RemoteRecentLocation, String>;

pub struct RemoteSessions {
    pub live_endpoints: HashSet<String>,
    pub unreachable_locations: HashSet<RemoteRecentLocation>,
}

impl RemoteSessions {
    pub fn process_without_sessions() -> Self {
        Self { live_endpoints: HashSet::new(), unreachable_locations: HashSet::new() }
    }
}

pub async fn list(
    store: &store::SqlStore,
    profile: RecentRepositoryProfile,
) -> Result<Vec<RecentRepositoryEntry>> {
    store.list_recent_repositories(profile).await
}

pub fn recorded_identities(
    store: &store::SqlStore,
    grantee: store::DurableGrantee,
) -> Result<HashMap<String, Vec<String>>> {
    let grants = store::load_authorized_repositories(store, grantee)?;
    Ok(grants.grants.into_iter().fold(HashMap::new(), |mut indexed, grant| {
        indexed.entry(grant.canonical_path).or_default().push(grant.identity);
        indexed
    }))
}

fn local_availability(
    path: &str,
    recorded: &HashMap<String, Vec<String>>,
) -> Result<RecentRepositoryAvailability> {
    match recorded.get(path) {
        Some(identities) if !identities.is_empty() => {
            let current = crate::repository_scope::repository_identity_from_directory(
                std::path::Path::new(path),
            )?;
            if identities.iter().any(|identity| identity == current.as_str()) {
                Ok(RecentRepositoryAvailability::Available)
            } else {
                Ok(RecentRepositoryAvailability::IdentityChanged)
            }
        }
        _ => Ok(RecentRepositoryAvailability::Available),
    }
}

fn is_session_endpoint(host: &str, path: &str) -> bool {
    let Some((digits, rest)) = host.split_once(SESSION_AUTHORITY_SEPARATOR) else {
        return false;
    };
    if digits.starts_with('0') {
        return false;
    }
    let Ok(session_length) = digits.parse::<usize>() else {
        return false;
    };
    let Some(session) = rest.get(..session_length) else {
        return false;
    };
    let Some(incarnation) =
        rest.get(session_length..).and_then(|tail| tail.strip_prefix(SESSION_AUTHORITY_SEPARATOR))
    else {
        return false;
    };
    valid_identifier(session)
        && valid_identifier(incarnation)
        && path.strip_prefix(PATH_SEPARATOR).is_some_and(valid_identifier)
}

fn derived_label(path: &str) -> Result<String> {
    path.rsplit(PATH_SEPARATOR)
        .find(|segment| !segment.is_empty())
        .map(|segment| segment.trim_end_matches(BARE_REPOSITORY_SUFFIX))
        .filter(|stem| !stem.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| Error::RepositoryUriInvalid {
            input: path.to_owned(),
            reason: REMOTE_PATH_WITHOUT_STEM,
        })
}

fn query_value<'a>(query: &'a str, name: &str) -> Option<&'a str> {
    query.split(PARAMETER_SEPARATOR).find_map(|parameter| {
        parameter
            .split_once(KEY_VALUE_SEPARATOR)
            .filter(|(key, _)| *key == name)
            .map(|(_, value)| value)
    })
}

fn recorded_label(query: &str) -> Result<Option<String>> {
    let Some(encoded) = query_value(query, LABEL_PARAMETER) else {
        return Ok(None);
    };
    let label = percent_decode_component(&percent_decode_component(encoded)?)?;
    Ok((!label.trim().is_empty()).then_some(label))
}

fn recorded_port(query: &str, input: &str) -> Result<Option<u16>> {
    let Some(raw) = query_value(query, PORT_PARAMETER) else {
        return Ok(None);
    };
    let port = raw.parse::<u16>().map_err(|_| Error::RepositoryUriInvalid {
        input: input.to_owned(),
        reason: REMOTE_PORT_INVALID,
    })?;
    Ok((port != SSH_CONFIG_PORT).then_some(port))
}

fn recorded_user(query: Option<&str>) -> Result<Option<String>> {
    let Some(encoded) = query.and_then(|query| query_value(query, USER_PARAMETER)) else {
        return Ok(None);
    };
    let user = percent_decode_component(&encoded.replace(FORM_SPACE, DECODED_SPACE))?;
    Ok((!user.is_empty()).then_some(user))
}

fn remote_label(query: Option<&str>, path: &str) -> Result<String> {
    if let Some(query) = query
        && let Some(label) = recorded_label(query)?
    {
        return Ok(label);
    }
    derived_label(path)
}

fn resolved_port(
    authority_port: Option<u16>,
    query: Option<&str>,
    input: &str,
) -> Result<Option<u16>> {
    match (authority_port, query) {
        (Some(port), _) => Ok(Some(port)),
        (None, Some(query)) => recorded_port(query, input),
        (None, None) => Ok(None),
    }
}

fn remote_descriptor(
    query: Option<&str>,
    host: String,
    authority_port: Option<u16>,
    remote_path: String,
    input: &str,
) -> Result<RecentRemoteRepository> {
    let port = resolved_port(authority_port, query, input)?;
    let label = remote_label(query, &remote_path)?;
    Ok(RecentRemoteRepository { host, port, remote_path, label, live_endpoint: None })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReconnectableRemoteRecent {
    pub descriptor: RecentRemoteRepository,
    pub user: Option<String>,
}

impl ReconnectableRemoteRecent {
    pub fn location(&self) -> RemoteRecentLocation {
        RemoteRecentLocation {
            host: self.descriptor.host.clone(),
            user: self.user.clone(),
            port: self.descriptor.port,
            remote_path: self.descriptor.remote_path.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RemoteRecentTarget {
    Reconnectable(ReconnectableRemoteRecent),
    Session,
}

pub fn remote_endpoint_identity(path: &str) -> Result<Option<(String, Option<u16>, String)>> {
    if !is_remote_endpoint(path) {
        return Ok(None);
    }
    let (location, query) = match path.split_once(QUERY_SEPARATOR) {
        Some((location, query)) => (location, Some(query)),
        None => (path, None),
    };
    let identity = parse_repository_endpoint(location).and_then(|endpoint| match endpoint {
        RepositoryEndpoint::Remote { host, port, path: remote_path } => {
            Ok(Some((host, resolved_port(port, query, path)?, remote_path)))
        }
        RepositoryEndpoint::Local { .. } => Ok(None),
    });
    match identity {
        Err(Error::RepositoryUriInvalid { .. }) => Ok(None),
        other => other,
    }
}

pub fn remote_recent_target(path: &str) -> Result<RemoteRecentTarget> {
    let (location, query) = match path.split_once(QUERY_SEPARATOR) {
        Some((location, query)) => (location, Some(query)),
        None => (path, None),
    };
    let RepositoryEndpoint::Remote { host, port, path: remote_path } =
        parse_repository_endpoint(location)?
    else {
        return Err(Error::RepositoryUriInvalid {
            input: path.to_owned(),
            reason: REMOTE_PATH_IS_LOCAL,
        });
    };
    if query.is_none() && is_session_endpoint(&host, &remote_path) {
        return Ok(RemoteRecentTarget::Session);
    }
    let descriptor = remote_descriptor(query, host, port, remote_path, path)?;
    let user = recorded_user(query)?;
    Ok(RemoteRecentTarget::Reconnectable(ReconnectableRemoteRecent { descriptor, user }))
}

fn classify_remote(entry: &mut RecentRepositoryEntry, sessions: &RemoteSessions) -> Result<()> {
    match remote_recent_target(&entry.path) {
        Ok(RemoteRecentTarget::Session) => {
            entry.availability = (!sessions.live_endpoints.contains(&entry.path))
                .then_some(RecentRepositoryAvailability::RemoteSessionExpired);
            entry.remote = None;
        }
        Ok(RemoteRecentTarget::Reconnectable(target)) => {
            entry.availability = sessions
                .unreachable_locations
                .contains(&target.location())
                .then_some(RecentRepositoryAvailability::RemoteHostUnreachable);
            entry.remote = Some(target.descriptor);
        }
        Err(Error::RepositoryUriInvalid { .. }) => {
            entry.availability = Some(RecentRepositoryAvailability::InvalidRepository);
            entry.remote = None;
        }
        Err(error) => return Err(error),
    }
    Ok(())
}

pub fn describe(entry: &RecentRepositoryEntry) -> String {
    match (&entry.remote, entry.availability) {
        (Some(RecentRemoteRepository { host, port: Some(port), remote_path, .. }), _) => {
            format!("{host}:{port}:{remote_path}")
        }
        (Some(RecentRemoteRepository { host, port: None, remote_path, .. }), _) => {
            format!("{host}:{remote_path}")
        }
        (None, Some(RecentRepositoryAvailability::RemoteSessionExpired)) => {
            REMOTE_SESSION_EXPIRED_TEXT.to_owned()
        }
        (None, _) => entry.path.clone(),
    }
}

pub fn classify_with_locations(
    entries: &mut [RecentRepositoryEntry],
    recorded: &HashMap<String, Vec<String>>,
    sessions: &RemoteSessions,
    live_locations: &LiveLocations,
) -> Result<()> {
    classify(entries, recorded, sessions)?;
    for entry in entries.iter_mut() {
        if let Some(remote) = entry.remote.as_mut()
            && let RemoteRecentTarget::Reconnectable(target) = remote_recent_target(&entry.path)?
        {
            remote.live_endpoint = live_locations.get(&target.location()).cloned();
        }
    }
    Ok(())
}

pub fn classify(
    entries: &mut [RecentRepositoryEntry],
    recorded: &HashMap<String, Vec<String>>,
    sessions: &RemoteSessions,
) -> Result<()> {
    for entry in entries.iter_mut() {
        entry.availability = match parse_repository_endpoint(&entry.path) {
            Ok(RepositoryEndpoint::Remote { .. }) => {
                classify_remote(entry, sessions)?;
                continue;
            }
            Ok(RepositoryEndpoint::Local { .. }) => {
                Some(match git_engine::repository_metadata(&entry.path) {
                    Ok(_) => local_availability(&entry.path, recorded)?,
                    Err(error) if shared_errors::is_repository_unavailable_code(error.code()) => {
                        match git_engine::repository_unavailable_reason(std::path::Path::new(
                            &entry.path,
                        )) {
                            RepositoryUnavailableReason::Missing => {
                                RecentRepositoryAvailability::Missing
                            }
                            RepositoryUnavailableReason::InvalidRepository => {
                                RecentRepositoryAvailability::InvalidRepository
                            }
                            RepositoryUnavailableReason::PermissionDenied => {
                                RecentRepositoryAvailability::PermissionDenied
                            }
                        }
                    }
                    Err(error) => return Err(error),
                })
            }
            Err(Error::RepositoryUriInvalid { .. }) => {
                Some(RecentRepositoryAvailability::InvalidRepository)
            }
            Err(error) => return Err(error),
        };
    }
    Ok(())
}

pub async fn replace(
    store: &store::SqlStore,
    profile: RecentRepositoryProfile,
    entries: Vec<RecentRepositoryEntry>,
) -> Result<()> {
    store.replace_recent_repositories(profile, entries).await
}

pub async fn remove(
    store: &store::SqlStore,
    profile: RecentRepositoryProfile,
    path: &str,
) -> Result<RecentRepositoryEntry> {
    let mut entries = list(store, profile).await?;
    let position = entries
        .iter()
        .position(|entry| entry.path == path)
        .ok_or_else(|| Error::Validation { reason: RECENT_NOT_LISTED.to_owned() })?;
    let removed = entries.remove(position);
    replace(store, profile, entries).await?;
    Ok(removed)
}
