use std::path::Path;

use super::settings::ShellPage;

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

pub fn repository_tab_label(path: &Path) -> String {
    match path.file_name() {
        Some(name) => name.to_string_lossy().into_owned(),
        None => path.display().to_string(),
    }
}
