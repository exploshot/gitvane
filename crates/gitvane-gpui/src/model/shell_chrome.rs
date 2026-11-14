use std::collections::HashSet;
use std::path::Path;

use shared_errors::{Error, Result};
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
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TabStatus {
    Local,
    Remote { host: String, health: RemoteHealth },
    Unresolved,
    Restoring,
    Unavailable,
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

    pub fn awaiting_connection(self) -> Self {
        match self {
            Self::Remote { host, health: RemoteHealth::Disconnected } => {
                Self::Remote { host, health: RemoteHealth::Reconnecting }
            }
            other => other,
        }
    }
}

#[derive(Debug, Default)]
pub struct HostLookupReports {
    seen: HashSet<(String, String)>,
}

impl HostLookupReports {
    pub fn first_report(&mut self, endpoint: &str, detail: &str) -> bool {
        self.seen.insert((endpoint.to_owned(), detail.to_owned()))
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
