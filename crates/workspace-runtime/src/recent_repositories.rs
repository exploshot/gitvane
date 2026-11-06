use std::collections::HashMap;

use shared_errors::{Error, Result};
use shared_types::endpoint::percent_decode_component;
use shared_types::recent_repositories::{
    RecentRemoteRepository, RecentRepositoryAvailability, RecentRepositoryEntry,
    RecentRepositoryProfile,
};
use shared_types::{RepositoryEndpoint, RepositoryUnavailableReason, parse_repository_endpoint};

const QUERY_SEPARATOR: char = '?';
const PARAMETER_SEPARATOR: char = '&';
const KEY_VALUE_SEPARATOR: char = '=';
const LABEL_PARAMETER: &str = "label";
const SESSION_AUTHORITY_SEPARATOR: char = '-';
const PATH_SEPARATOR: char = '/';
const BARE_REPOSITORY_SUFFIX: &str = ".git";
const SESSION_IDENTIFIER_BYTES: std::ops::RangeInclusive<usize> = 16..=128;
pub const REMOTE_SESSION_EXPIRED_TEXT: &str = "Remote session ended; reconnect to identify it";

pub async fn load(
    store: &store::SqlStore,
    profile: RecentRepositoryProfile,
    legacy_entries: Vec<RecentRepositoryEntry>,
) -> Result<Vec<RecentRepositoryEntry>> {
    store.load_recent_repositories(profile, legacy_entries).await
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

fn is_session_identifier(value: &str) -> bool {
    SESSION_IDENTIFIER_BYTES.contains(&value.len())
        && value.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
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
    is_session_identifier(session)
        && is_session_identifier(incarnation)
        && path.strip_prefix(PATH_SEPARATOR).is_some_and(is_session_identifier)
}

fn derived_label(path: &str, host: &str) -> String {
    let stem = path
        .rsplit(PATH_SEPARATOR)
        .find(|segment| !segment.is_empty())
        .map(|segment| segment.trim_end_matches(BARE_REPOSITORY_SUFFIX));
    match stem {
        Some(stem) if !stem.is_empty() => stem.to_owned(),
        _ => host.to_owned(),
    }
}

fn recorded_label(query: &str) -> Result<Option<String>> {
    let encoded = query.split(PARAMETER_SEPARATOR).find_map(|parameter| {
        parameter
            .split_once(KEY_VALUE_SEPARATOR)
            .filter(|(key, _)| *key == LABEL_PARAMETER)
            .map(|(_, value)| value)
    });
    let Some(encoded) = encoded else {
        return Ok(None);
    };
    let label = percent_decode_component(&percent_decode_component(encoded)?)?;
    Ok((!label.trim().is_empty()).then_some(label))
}

fn remote_label(query: Option<&str>, path: &str, host: &str) -> Result<String> {
    if let Some(query) = query {
        if let Some(label) = recorded_label(query)? {
            return Ok(label);
        }
    }
    Ok(derived_label(path, host))
}

fn classify_remote(entry: &mut RecentRepositoryEntry) -> Result<()> {
    let (location, query) = match entry.path.split_once(QUERY_SEPARATOR) {
        Some((location, query)) => (location, Some(query)),
        None => (entry.path.as_str(), None),
    };
    let (host, remote_path) = match parse_repository_endpoint(location) {
        Ok(RepositoryEndpoint::Remote { host, path, .. }) => (host, path),
        Ok(RepositoryEndpoint::Local { .. }) => {
            entry.availability = Some(RecentRepositoryAvailability::InvalidRepository);
            return Ok(());
        }
        Err(Error::RepositoryUriInvalid { .. }) => {
            entry.availability = Some(RecentRepositoryAvailability::InvalidRepository);
            return Ok(());
        }
        Err(error) => return Err(error),
    };
    if query.is_none() && is_session_endpoint(&host, &remote_path) {
        entry.availability = Some(RecentRepositoryAvailability::RemoteSessionExpired);
        entry.remote = None;
        return Ok(());
    }
    let label = match remote_label(query, &remote_path, &host) {
        Ok(label) => label,
        Err(Error::RepositoryUriInvalid { .. }) => {
            entry.availability = Some(RecentRepositoryAvailability::InvalidRepository);
            return Ok(());
        }
        Err(error) => return Err(error),
    };
    entry.availability = None;
    entry.remote = Some(RecentRemoteRepository { host, remote_path, label });
    Ok(())
}

pub fn describe(entry: &RecentRepositoryEntry) -> String {
    match (&entry.remote, entry.availability) {
        (Some(remote), _) => format!("{}:{}", remote.host, remote.remote_path),
        (None, Some(RecentRepositoryAvailability::RemoteSessionExpired)) => {
            REMOTE_SESSION_EXPIRED_TEXT.to_owned()
        }
        (None, _) => entry.path.clone(),
    }
}

pub fn classify(
    entries: &mut [RecentRepositoryEntry],
    recorded: &HashMap<String, Vec<String>>,
) -> Result<()> {
    for entry in entries.iter_mut() {
        entry.availability = match parse_repository_endpoint(&entry.path) {
            Ok(RepositoryEndpoint::Remote { .. }) => {
                classify_remote(entry)?;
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
