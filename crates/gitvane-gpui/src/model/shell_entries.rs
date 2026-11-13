use std::path::Path;

use super::settings::ShellPage;
use crate::copy;
use shared_errors::{Error, Result};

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

pub fn repository_tab_label(path: &Path) -> Result<String> {
    let name = path
        .file_name()
        .ok_or_else(|| Error::Validation { reason: copy::REPOSITORY_PATH_UNNAMED.to_owned() })?;
    Ok(name.to_string_lossy().into_owned())
}
