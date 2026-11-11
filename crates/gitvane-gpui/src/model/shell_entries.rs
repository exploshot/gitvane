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
    pub selected: bool,
}

pub fn shell_entries(page: ShellPage, repository_open: bool) -> Vec<ShellEntry> {
    let dashboard =
        page == ShellPage::Dashboard || (page == ShellPage::Workspace && !repository_open);
    let mut entries = vec![ShellEntry {
        kind: ShellEntryKind::Dashboard,
        page: ShellPage::Dashboard,
        selected: dashboard,
    }];
    if repository_open {
        entries.push(ShellEntry {
            kind: ShellEntryKind::Repository,
            page: ShellPage::Workspace,
            selected: page == ShellPage::Workspace,
        });
    }
    entries
}

pub fn repository_tab_label(path: &Path) -> Result<String> {
    let name = path
        .file_name()
        .ok_or_else(|| Error::Validation { reason: copy::REPOSITORY_PATH_UNNAMED.to_owned() })?;
    Ok(name.to_string_lossy().into_owned())
}
