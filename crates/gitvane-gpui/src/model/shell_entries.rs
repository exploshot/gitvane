use std::path::Path;

use super::settings::ShellPage;
use crate::copy;
use crate::remote::RemoteRuntime;
use shared_errors::{Error, Result};
use shared_types::endpoint::is_remote_endpoint;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellEntryKind {
    Dashboard,
    Repository,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShellEntry {
    pub kind: ShellEntryKind,
    pub page: ShellPage,
    pub tab: Option<usize>,
    pub selected: bool,
}

pub fn shell_entries(
    page: ShellPage,
    tab_count: usize,
    active_tab: Option<usize>,
) -> Vec<ShellEntry> {
    let dashboard =
        page == ShellPage::Dashboard || (page == ShellPage::Workspace && tab_count == 0);
    let mut entries = vec![ShellEntry {
        kind: ShellEntryKind::Dashboard,
        page: ShellPage::Dashboard,
        tab: None,
        selected: dashboard,
    }];
    entries.extend((0..tab_count).map(|index| ShellEntry {
        kind: ShellEntryKind::Repository,
        page: ShellPage::Workspace,
        tab: Some(index),
        selected: page == ShellPage::Workspace && active_tab == Some(index),
    }));
    entries
}

pub struct RepositoryDisplay {
    pub name: String,
    pub location: Option<String>,
}

pub fn repository_display(
    path: &Path,
    remote: Option<&RemoteRuntime>,
) -> Result<RepositoryDisplay> {
    if let Some(text) = path.to_str().filter(|text| is_remote_endpoint(text)) {
        return remote_display(text, remote);
    }
    let name = path
        .file_name()
        .ok_or_else(|| Error::Validation { reason: copy::REPOSITORY_PATH_UNNAMED.to_owned() })?;
    Ok(RepositoryDisplay { name: name.to_string_lossy().into_owned(), location: None })
}

fn remote_display(endpoint: &str, remote: Option<&RemoteRuntime>) -> Result<RepositoryDisplay> {
    let display = remote.ok_or(Error::RemoteSessionUnavailable)?.repository_display(endpoint)?;
    Ok(RepositoryDisplay { name: display.name, location: Some(display.location) })
}
