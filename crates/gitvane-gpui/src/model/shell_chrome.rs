use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use gitvane_core::live_jobs::connection_failure;
use shared_errors::{Error, RemoteConnectError, Result};
use shared_types::remote_connect::{RemoteRepositoryEvent, RemoteRepositoryEventKind};
use shared_types::remote_events::InvalidationKind;
use shared_types::{RepositoryEndpoint, parse_repository_endpoint};

use super::settings::ShellPage;
use crate::copy;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChromeAction {
    Select(ShellPage),
    SelectTab(usize),
    CloseTab(usize),
    Back,
    Forward,
    OpenRepository,
    ToggleTabMenu,
    DismissTabMenu,
    ToggleSourceMenu,
    DismissSourceMenu,
    ToggleAccountMenu,
    DismissAccountMenu,
    ManageAccounts,
    OpenRemoteConnect,
    OpenClone,
    OpenForgeClone,
    OpenFeedback,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowControlAction {
    Minimize,
    ToggleMaximize,
    Close,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteHealth {
    Connected,
    Reconnecting,
    Disconnected,
    NotWatching,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TabStatus {
    Local,
    Remote { host: String, health: RemoteHealth },
    Unresolved,
    Restoring,
    Unavailable,
    Review,
}

impl TabStatus {
    pub fn for_path(path: &Path, host_of: impl FnOnce(&str) -> Result<String>) -> Self {
        let Some(text) = path.to_str() else {
            return Self::Unresolved;
        };
        match parse_repository_endpoint(text) {
            Ok(RepositoryEndpoint::Local { .. }) => Self::Local,
            Ok(RepositoryEndpoint::Remote { .. }) => match host_of(text) {
                Ok(host) => Self::Remote { host, health: RemoteHealth::Connected },
                Err(Error::RemoteSessionUnavailable) => Self::Remote {
                    host: copy::TAB_REMOTE_FALLBACK_HOST.to_owned(),
                    health: RemoteHealth::Disconnected,
                },
                Err(_) => Self::Unresolved,
            },
            Err(_) => Self::Unresolved,
        }
    }
}

impl TabStatus {
    pub fn observed(self, health: Option<RemoteHealth>) -> Self {
        match (self, health) {
            (Self::Remote { host, .. }, Some(health)) => Self::Remote { host, health },
            (status, _) => status,
        }
    }
}

#[derive(Debug, Default)]
pub struct RemoteHealthBoard {
    observed: HashMap<String, RemoteHealth>,
}

impl RemoteHealthBoard {
    fn unwatched(&self) -> Vec<String> {
        self.observed
            .iter()
            .filter(|(_, health)| **health == RemoteHealth::NotWatching)
            .map(|(endpoint, _)| endpoint.clone())
            .collect()
    }

    pub fn apply(&mut self, event: &RemoteRepositoryEvent) -> Vec<String> {
        let endpoint = event.endpoint();
        let mut recovered = self.unwatched();
        match event.event() {
            RemoteRepositoryEventKind::Reconnecting => {
                self.observed.insert(endpoint.to_owned(), RemoteHealth::Reconnecting);
            }
            RemoteRepositoryEventKind::Disconnected { .. }
            | RemoteRepositoryEventKind::ReconnectFailed { .. } => {
                self.observed.insert(endpoint.to_owned(), RemoteHealth::Disconnected);
            }
            RemoteRepositoryEventKind::Reconnected { catalog } => {
                self.observed.remove(endpoint);
                for repository in catalog.repositories() {
                    self.observed.remove(repository.endpoint());
                }
            }
            RemoteRepositoryEventKind::Invalidated {
                kind: InvalidationKind::WatchStopped, ..
            } => {
                self.observed.insert(endpoint.to_owned(), RemoteHealth::NotWatching);
            }
            RemoteRepositoryEventKind::Invalidated { .. }
            | RemoteRepositoryEventKind::StagingJobRegistered { .. } => {}
        }
        recovered
            .retain(|endpoint| self.observed.get(endpoint) != Some(&RemoteHealth::NotWatching));
        recovered
    }

    pub fn rewatched(&mut self, endpoint: &str) {
        if self.observed.get(endpoint) == Some(&RemoteHealth::NotWatching) {
            self.observed.remove(endpoint);
        }
    }

    pub fn health(&self, path: &Path) -> Option<RemoteHealth> {
        path.to_str().and_then(|endpoint| self.observed.get(endpoint)).copied()
    }
}

pub fn shares_remote_host(lost: &str, open: &Path) -> bool {
    matches!(
        (open.to_str().map(parse_repository_endpoint), parse_repository_endpoint(lost)),
        (
            Some(Ok(RepositoryEndpoint::Remote { host: open, .. })),
            Ok(RepositoryEndpoint::Remote { host: lost, .. }),
        ) if open == lost
    )
}

pub fn reconnected_repository(
    path: &Path,
    label: &str,
    event: &RemoteRepositoryEvent,
) -> Result<Option<PathBuf>> {
    let RemoteRepositoryEventKind::Reconnected { catalog } = event.event() else {
        return Ok(None);
    };
    let endpoint = path
        .to_str()
        .ok_or_else(|| Error::Validation { reason: copy::TAB_PATH_NOT_UTF8.to_owned() })?;
    let RepositoryEndpoint::Remote { host, .. } = parse_repository_endpoint(endpoint)? else {
        return Ok(None);
    };
    let RepositoryEndpoint::Remote { host: previous, .. } =
        parse_repository_endpoint(event.endpoint())?
    else {
        return Err(connection_failure(RemoteConnectError::InvalidEvent));
    };
    if host != previous {
        return Ok(None);
    }
    let Some(repository) =
        catalog.repositories().iter().find(|repository| repository.label().as_str() == label)
    else {
        return if endpoint == event.endpoint() {
            Err(connection_failure(RemoteConnectError::InvalidCatalog))
        } else {
            Ok(None)
        };
    };
    Ok((endpoint != repository.endpoint()).then(|| PathBuf::from(repository.endpoint())))
}

#[derive(Debug, Default)]
pub struct HostLookupReports {
    seen: HashSet<(String, String)>,
}

impl HostLookupReports {
    pub fn first_report(&mut self, endpoint: &str, detail: &str) -> bool {
        self.seen.insert((endpoint.to_owned(), detail.to_owned()))
    }

    pub fn recovered(&mut self, endpoint: &str) {
        self.seen.retain(|(seen, _)| seen != endpoint);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellHistory {
    visited: Vec<ShellPage>,
    cursor: usize,
}

impl ShellHistory {
    pub fn new(first: ShellPage) -> Self {
        Self { visited: vec![first], cursor: 0 }
    }

    pub fn record(&mut self, page: ShellPage) {
        if self.visited.get(self.cursor) == Some(&page) {
            return;
        }
        self.visited.truncate(self.cursor + 1);
        self.visited.push(page);
        self.cursor = self.visited.len() - 1;
    }

    pub fn forget(&mut self, page: ShellPage) {
        self.visited.retain(|visited| *visited != page);
        self.visited.dedup();
        self.cursor = self.visited.len().saturating_sub(1);
    }

    pub fn back(&mut self) -> Option<ShellPage> {
        let target = self.cursor.checked_sub(1)?;
        self.cursor = target;
        self.visited.get(target).copied()
    }

    pub fn forward(&mut self) -> Option<ShellPage> {
        let target = self.cursor + 1;
        let page = self.visited.get(target).copied()?;
        self.cursor = target;
        Some(page)
    }

    pub fn can_go_back(&self) -> bool {
        self.cursor > 0
    }

    pub fn can_go_forward(&self) -> bool {
        self.cursor + 1 < self.visited.len()
    }
}
