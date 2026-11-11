use std::path::Path;

use super::settings::ShellPage;
use crate::copy;

const REMOTE_SCHEME: &str = "remote://";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChromeAction {
    Select(ShellPage),
    CloseRepository,
    Back,
    Forward,
    OpenRepository,
    ToggleTabMenu,
    DismissTabMenu,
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
    Syncing,
    Reconnecting,
    Disconnected,
}

impl RemoteHealth {
    pub const ALL: [Self; 4] =
        [Self::Connected, Self::Syncing, Self::Reconnecting, Self::Disconnected];

    pub fn label(self) -> &'static str {
        match self {
            Self::Connected => copy::REMOTE_HEALTH_CONNECTED,
            Self::Syncing => copy::REMOTE_HEALTH_SYNCING,
            Self::Reconnecting => copy::REMOTE_HEALTH_RECONNECTING,
            Self::Disconnected => copy::REMOTE_HEALTH_DISCONNECTED,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TabStatus {
    Local,
    Remote { host: String, health: RemoteHealth },
}

impl TabStatus {
    pub fn for_path(path: &Path) -> Self {
        let text = path.to_string_lossy();
        let remote = text
            .get(..REMOTE_SCHEME.len())
            .is_some_and(|scheme| scheme.eq_ignore_ascii_case(REMOTE_SCHEME));
        if remote {
            Self::Remote {
                host: copy::TAB_REMOTE_HOST_FALLBACK.to_owned(),
                health: RemoteHealth::Disconnected,
            }
        } else {
            Self::Local
        }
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
