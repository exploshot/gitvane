use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Instant;

use gitvane_terminal::{
    AgentFolderAccess, GridSize, Session, SessionChange, SessionEndReason, SpawnRequest,
};
use shared_types::IsolationClass;

use crate::machine_terminal::MACHINE_WORKTREE;
use crate::{copy, theme};

pub fn take_whole_lines(remainder: f32, delta: f32) -> (i32, f32) {
    let total = remainder + delta;
    let whole = total.trunc();
    (whole as i32, total - whole)
}

pub fn terminal_line_for_row(display_offset: usize, row: u16) -> i32 {
    i32::from(row) - display_offset as i32
}

pub fn terminal_row_for_line(display_offset: usize, line: i32) -> Option<u16> {
    u16::try_from(line + display_offset as i32).ok()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalFolder {
    pub path: PathBuf,
    pub programs: Vec<String>,
}

pub struct AgentFolder {
    pub path: PathBuf,
    pub isolation: IsolationClass,
    pub working: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AgentFolders {
    contained: BTreeMap<PathBuf, bool>,
    working: BTreeSet<PathBuf>,
}

impl AgentFolders {
    pub fn learn(&mut self, folders: impl IntoIterator<Item = AgentFolder>) {
        self.working.clear();
        for folder in folders {
            if folder.working && folder.isolation == IsolationClass::Host {
                self.working.insert(folder.path.clone());
            }
            *self.contained.entry(folder.path).or_insert(false) |=
                folder.isolation == IsolationClass::MicroVm;
        }
    }

    pub fn allows_terminal(&self, directory: &Path) -> bool {
        match self.contained.get(directory) {
            Some(contained) => !contained,
            None => !directory
                .components()
                .any(|part| part.as_os_str() == git_engine::AGENT_WORKTREE_DIRECTORY),
        }
    }

    pub fn access(&self, directory: &Path) -> Option<AgentFolderAccess> {
        let resolved = std::fs::canonicalize(directory);
        let refused = !self.allows_terminal(directory)
            || resolved.as_ref().is_ok_and(|target| !self.allows_terminal(target));
        let host = resolved.is_ok_and(|target| self.contained.get(&target) == Some(&false));
        let granted = if host { AgentFolderAccess::HostRun } else { AgentFolderAccess::Refused };
        (!refused).then_some(granted)
    }

    pub fn is_working(&self, directory: &Path) -> bool {
        self.working.contains(directory)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TerminalTabId(u64);

impl fmt::Display for TerminalTabId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}", self.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalEndReason {
    Exited { code: i32, at_once: bool },
    Signaled { signal: i32, at_once: bool },
    Failed { kind: std::io::ErrorKind },
    RunEnded,
}

impl From<SessionEndReason> for TerminalEndReason {
    fn from(reason: SessionEndReason) -> Self {
        match reason {
            SessionEndReason::Exited { code } => TerminalEndReason::Exited { code, at_once: false },
            SessionEndReason::Signaled { signal } => {
                TerminalEndReason::Signaled { signal, at_once: false }
            }
            SessionEndReason::Failed { kind } => TerminalEndReason::Failed { kind },
            SessionEndReason::RunEnded => TerminalEndReason::RunEnded,
        }
    }
}

impl TerminalEndReason {
    pub fn message(self) -> String {
        match self {
            TerminalEndReason::Exited { code: 0, at_once: true } => {
                copy::TERMINAL_ENDED_AT_ONCE.to_owned()
            }
            TerminalEndReason::Exited { code, at_once } => {
                copy::terminal_end_line(at_once, copy::terminal_exited_message(code))
            }
            TerminalEndReason::Signaled { signal, at_once } => {
                copy::terminal_end_line(at_once, copy::terminal_signaled_message(signal))
            }
            TerminalEndReason::Failed { .. } => copy::TERMINAL_SHELL_FAILED.to_owned(),
            TerminalEndReason::RunEnded => copy::TERMINAL_VM_RUN_ENDED.to_owned(),
        }
    }

    pub fn closes_tab(self) -> bool {
        matches!(self, TerminalEndReason::Exited { code: 0, at_once: false })
    }

    fn after(self, age: std::time::Duration) -> Self {
        let at_once = age < theme::TERMINAL_ENDED_AT_ONCE_WITHIN;
        match self {
            TerminalEndReason::Exited { code, .. } => TerminalEndReason::Exited { code, at_once },
            TerminalEndReason::Signaled { signal, .. } => {
                TerminalEndReason::Signaled { signal, at_once }
            }
            TerminalEndReason::Failed { .. } | TerminalEndReason::RunEnded => self,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalTabKind {
    Shell,
    Machine,
    Watch,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerminalTabStatus {
    Running,
    Ended(TerminalEndReason),
    FailedToStart(&'static str),
}

pub struct TerminalOpenRequest {
    pub directory: PathBuf,
    pub size: GridSize,
    pub descriptor_limit: Option<u64>,
    pub environment: Vec<(OsString, OsString)>,
    pub shell: Option<PathBuf>,
    pub agent_folder: AgentFolderAccess,
}

fn default_tab_name(directory: &Path) -> String {
    let candidate = directory
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty());
    match candidate {
        Some(name) => name,
        None => copy::TERMINAL_UNNAMED_TAB.as_str().to_owned(),
    }
}

fn spawn(request: TerminalOpenRequest) -> (Option<Session>, TerminalTabStatus) {
    let spawn_request = SpawnRequest {
        directory: request.directory,
        size: request.size,
        descriptor_limit: request.descriptor_limit,
        environment: request.environment,
        shell: request.shell,
        agent_folder: request.agent_folder,
    };
    match Session::spawn(spawn_request) {
        Ok(session) => (Some(session), TerminalTabStatus::Running),
        Err(error) => {
            (None, TerminalTabStatus::FailedToStart(copy::terminal_error_message(&error).as_str()))
        }
    }
}

pub struct TerminalTab {
    id: TerminalTabId,
    directory: PathBuf,
    custom_name: Option<String>,
    session: Option<Session>,
    status: TerminalTabStatus,
    started: Instant,
    kind: TerminalTabKind,
}

impl TerminalTab {
    pub fn id(&self) -> TerminalTabId {
        self.id
    }

    pub fn directory(&self) -> &Path {
        &self.directory
    }

    pub fn name(&self) -> String {
        match &self.custom_name {
            Some(name) => name.clone(),
            None => default_tab_name(&self.directory),
        }
    }

    pub fn kind(&self) -> TerminalTabKind {
        self.kind
    }

    pub fn status(&self) -> &TerminalTabStatus {
        &self.status
    }

    pub fn session(&self) -> Option<&Session> {
        self.session.as_ref()
    }

    pub fn is_busy(&self) -> bool {
        self.running_program_label().is_some()
    }

    pub fn running_program_label(&self) -> Option<String> {
        let session = self.session.as_ref()?;
        match session.running_program() {
            Ok(Some(name)) => Some(name),
            Ok(None) => None,
            Err(_) => Some(copy::TERMINAL_RUNNING_PROGRAM_UNKNOWN.to_owned()),
        }
    }

    pub fn poll(&mut self) -> Option<SessionChange> {
        let change = self.session.as_ref()?.change();
        if let Some(reason) = change.ended
            && self.status == TerminalTabStatus::Running
        {
            let reason = TerminalEndReason::from(reason).after(self.started.elapsed());
            self.status = TerminalTabStatus::Ended(reason);
        }
        Some(change)
    }
}

#[derive(Default)]
pub struct TerminalWriters(Vec<(PathBuf, Session)>);

impl TerminalWriters {
    pub fn write_in(&self, folder: &Path) -> bool {
        self.0
            .iter()
            .any(|(directory, session)| directory.starts_with(folder) && !session.is_reaped())
    }
}

#[derive(Default)]
pub struct TerminalTabs {
    tabs: Vec<TerminalTab>,
    active: Option<TerminalTabId>,
    next_id: u64,
    closing: Vec<(PathBuf, Session)>,
}

impl TerminalTabs {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.tabs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tabs.is_empty()
    }

    pub fn is_full(&self) -> bool {
        self.tabs.len() >= gitvane_terminal::MAX_TABS
    }

    pub fn iter(&self) -> impl Iterator<Item = &TerminalTab> {
        self.tabs.iter()
    }

    pub fn active_id(&self) -> Option<TerminalTabId> {
        self.active
    }

    pub fn active(&self) -> Option<&TerminalTab> {
        self.active.and_then(|id| self.tab(id))
    }

    pub fn tab(&self, id: TerminalTabId) -> Option<&TerminalTab> {
        self.tabs.iter().find(|tab| tab.id == id)
    }

    pub fn in_directory(&self, directory: &Path) -> Option<TerminalTabId> {
        let here = |tab: &&TerminalTab| {
            tab.directory == directory && tab.status == TerminalTabStatus::Running
        };
        self.active().filter(here).or_else(|| self.tabs.iter().find(here)).map(TerminalTab::id)
    }

    fn position(&self, id: TerminalTabId) -> Option<usize> {
        self.tabs.iter().position(|tab| tab.id == id)
    }

    pub fn poll(&mut self, id: TerminalTabId) -> Option<SessionChange> {
        self.tabs.iter_mut().find(|tab| tab.id == id)?.poll()
    }

    pub fn open(&mut self, request: TerminalOpenRequest) -> Option<TerminalTabId> {
        if self.is_full() {
            return None;
        }
        let directory = request.directory.clone();
        let (session, status) = spawn(request);
        let id = TerminalTabId(self.next_id);
        self.next_id += 1;
        let started = Instant::now();
        self.tabs.push(TerminalTab {
            id,
            directory,
            custom_name: None,
            session,
            status,
            started,
            kind: TerminalTabKind::Shell,
        });
        self.active = Some(id);
        Some(id)
    }

    pub fn attach(
        &mut self,
        session: Session,
        name: String,
        kind: TerminalTabKind,
    ) -> Option<TerminalTabId> {
        if self.is_full() {
            session.close();
            self.closing.push((PathBuf::from(MACHINE_WORKTREE), session));
            return None;
        }
        let id = TerminalTabId(self.next_id);
        self.next_id += 1;
        self.tabs.push(TerminalTab {
            id,
            directory: PathBuf::from(MACHINE_WORKTREE),
            custom_name: Some(name),
            session: Some(session),
            status: TerminalTabStatus::Running,
            started: Instant::now(),
            kind,
        });
        self.active = Some(id);
        Some(id)
    }

    pub fn restart(&mut self, id: TerminalTabId, request: TerminalOpenRequest) {
        let Some(index) = self.position(id) else { return };
        let (session, status) = spawn(request);
        if let Some(previous) = std::mem::replace(&mut self.tabs[index].session, session) {
            previous.close();
            self.closing.push((self.tabs[index].directory.clone(), previous));
        }
        self.tabs[index].status = status;
        self.tabs[index].started = Instant::now();
    }

    pub fn close(&mut self, id: TerminalTabId) {
        let Some(index) = self.position(id) else { return };
        if let Some(session) = self.tabs[index].session.take() {
            session.close();
            self.closing.push((self.tabs[index].directory.clone(), session));
        }
        self.tabs.remove(index);
        if self.active == Some(id) {
            self.active = self.tabs.get(index).or(self.tabs.last()).map(|tab| tab.id);
        }
    }

    fn prune_closing(&mut self) {
        self.closing.retain(|(_, session)| !session.is_reaped());
    }

    pub fn drain_sessions(&mut self) -> Vec<Session> {
        self.prune_closing();
        self.tabs
            .iter()
            .filter_map(TerminalTab::session)
            .cloned()
            .chain(self.closing.iter().map(|(_, session)| session.clone()))
            .collect()
    }

    pub fn writers(&self) -> TerminalWriters {
        let shells = self
            .tabs
            .iter()
            .filter(|tab| tab.kind == TerminalTabKind::Shell)
            .filter_map(|tab| Some((tab.directory.clone(), tab.session()?.clone())));
        TerminalWriters(shells.chain(self.closing.iter().cloned()).collect())
    }

    pub fn rename(&mut self, id: TerminalTabId, name: String) {
        let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == id) else { return };
        tab.custom_name = if name.trim().is_empty() { None } else { Some(name) };
    }

    pub fn activate(&mut self, id: TerminalTabId) {
        if self.position(id).is_some() {
            self.active = Some(id);
        }
    }

    fn step(&mut self, delta: isize) {
        let Some(current) = self.active.and_then(|id| self.position(id)) else {
            self.active = self.tabs.first().map(|tab| tab.id);
            return;
        };
        let length = self.tabs.len() as isize;
        let next = (current as isize + delta).rem_euclid(length) as usize;
        self.active = self.tabs.get(next).map(|tab| tab.id);
    }

    pub fn next(&mut self) {
        self.step(1);
    }

    pub fn previous(&mut self) {
        self.step(-1);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerminalPanelAction {
    NewTab,
    SelectTab(TerminalTabId),
    SelectNextTab,
    SelectPreviousTab,
    CloseTab(TerminalTabId),
    ConfirmCloseTab,
    CancelCloseTab,
    RestartTab(TerminalTabId),
    BeginRename(TerminalTabId),
    RenameEdit(String),
    CommitRename,
    CancelRename,
    ToggleSearch,
    SearchEdit(String),
    SearchNext,
    SearchPrevious,
    CloseSearch,
    ConfirmPaste,
    CancelPaste,
}
