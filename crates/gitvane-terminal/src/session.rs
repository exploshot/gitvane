use std::ffi::OsString;
use std::os::fd::AsFd;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use alacritty_terminal::term::TermMode;
use parking_lot::{Mutex, MutexGuard};
use rustix::io::retry_on_intr;
use rustix::process::{Pid, Signal, WaitId, WaitIdOptions, kill_process_group, waitid};
use shared_errors::{Error, TerminalError};

use crate::channel::{self, ChannelInput, ChannelOutput};
use crate::foreground;
use crate::guard::FilteredPiece;
use crate::keys::{
    self, KeyCode, KeyModifiers, KeyOutcome, KeyPress, MouseReport, ScrollBy, SelectionChange,
};
use crate::limits::{
    ADVANCE_BYTES, INPUT_QUEUE_BYTES, LOCK_BUDGET, MAX_ALTERNATE_SCROLL_LINES, MAX_COLUMNS,
    MAX_ROWS, MAX_SEARCH_QUERY_CHARS, MIN_COLUMNS, MIN_ROWS, READ_BYTES, REDRAW_INTERVAL,
    RESIZE_INTERVAL, SEARCH_BATCH_LINES, TERMINAL_CLOSE_GRACE,
};
use crate::links::{TerminalLink, TerminalLinkKind};
use crate::paste;
use crate::pty;
use crate::screen::{FindDirection, FindHit, Screen};
use crate::shell;
use crate::snapshot::ScreenSnapshot;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GridSize {
    pub columns: u16,
    pub rows: u16,
    pub cell_width: u16,
    pub cell_height: u16,
}

fn validate_grid_size(size: GridSize) -> Result<GridSize, Error> {
    if !(MIN_COLUMNS..=MAX_COLUMNS).contains(&size.columns)
        || !(MIN_ROWS..=MAX_ROWS).contains(&size.rows)
        || size.cell_width == 0
        || size.cell_height == 0
    {
        return Err(Error::Terminal { reason: TerminalError::InvalidGridSize });
    }
    Ok(size)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AgentFolderAccess {
    #[default]
    Refused,
    HostRun,
}

#[derive(Clone)]
pub struct SpawnRequest {
    pub directory: PathBuf,
    pub size: GridSize,
    pub descriptor_limit: Option<u64>,
    pub environment: Vec<(OsString, OsString)>,
    pub shell: Option<PathBuf>,
    pub agent_folder: AgentFolderAccess,
}

impl std::fmt::Debug for SpawnRequest {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SpawnRequest")
            .field("directory", &self.directory)
            .field("size", &self.size)
            .field("descriptor_limit", &self.descriptor_limit)
            .field("environment_count", &self.environment.len())
            .field("shell", &self.shell)
            .field("agent_folder", &self.agent_folder)
            .finish()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionEndReason {
    Exited { code: i32 },
    Signaled { signal: i32 },
    Failed { kind: std::io::ErrorKind },
    RunEnded,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SessionChange {
    pub screen_updated: bool,
    pub bell: bool,
    pub ended: Option<SessionEndReason>,
    pub drained: bool,
}

struct ChildState {
    ended: Option<SessionEndReason>,
    io_finished: bool,
    reaped: bool,
}

enum Peer {
    Process(Pid),
    Channel { input: Arc<dyn ChannelInput>, sizes: std::sync::mpsc::Sender<GridSize> },
}

struct SharedState {
    screen: Mutex<Screen>,
    controller: Mutex<Option<Arc<std::os::fd::OwnedFd>>>,
    input: Mutex<crate::input::InputQueue>,
    resize: Mutex<Option<GridSize>>,
    poller: polling::Poller,
    peer: Peer,
    child: Mutex<ChildState>,
    io_finished: parking_lot::Condvar,
    notify: tokio::sync::Notify,
    closing: AtomicBool,
    updated: AtomicBool,
    handles: std::sync::atomic::AtomicUsize,
    pending_bell: AtomicBool,
    directory: PathBuf,
    force_close: AtomicBool,
}

fn io_error(operation: &'static str, error: std::io::Error) -> Error {
    Error::Terminal { reason: TerminalError::Pty { operation, kind: error.kind() } }
}

fn notify(shared: &SharedState) {
    shared.updated.store(true, Ordering::Release);
    shared.notify.notify_waiters();
    shared.notify.notify_one();
}

fn directory_error(operation: &'static str, kind: std::io::ErrorKind) -> Error {
    Error::Terminal { reason: TerminalError::DirectoryUnavailable { operation, kind } }
}

fn validate_directory(path: &Path, access: AgentFolderAccess) -> Result<PathBuf, Error> {
    let canonical = std::fs::canonicalize(path)
        .map_err(|error| directory_error("canonicalize", error.kind()))?;
    let refused = canonical
        .components()
        .any(|component| component.as_os_str() == git_engine::AGENT_WORKTREE_DIRECTORY);
    if refused && access == AgentFolderAccess::Refused {
        return Err(directory_error("agent_worktree", std::io::ErrorKind::PermissionDenied));
    }
    Ok(canonical)
}

fn validate_input_size(text: &str) -> Result<(), Error> {
    if text.len() > INPUT_QUEUE_BYTES {
        return Err(Error::Terminal { reason: TerminalError::InputQueueFull });
    }
    Ok(())
}

fn write_raw(shared: &SharedState, bytes: &[u8]) -> Result<(), Error> {
    let mut input = shared.input.lock();
    if shared.closing.load(Ordering::Acquire) || shared.child.lock().ended.is_some() {
        return Err(Error::Terminal { reason: TerminalError::Ended });
    }
    input.push(bytes)?;
    drop(input);
    shared.poller.notify().map_err(|error| io_error("wake_input", error))
}

fn feed(shared: &Arc<SharedState>, raw: &[u8]) -> bool {
    let mut guard = shared.screen.lock();
    let mut budget_start = Instant::now();
    for chunk in raw.chunks(ADVANCE_BYTES) {
        if shared.closing.load(Ordering::Acquire) {
            return false;
        }
        let pieces = guard.filter(chunk);
        for piece in &pieces {
            match piece {
                FilteredPiece::Bytes(bytes) => {
                    let mut offset = 0;
                    while offset < bytes.len() {
                        let end = (offset + ADVANCE_BYTES).min(bytes.len());
                        guard.advance_bytes(&bytes[offset..end]);
                        offset = end;
                        if budget_start.elapsed() >= LOCK_BUDGET {
                            MutexGuard::unlock_fair(guard);
                            guard = shared.screen.lock();
                            budget_start = Instant::now();
                        }
                    }
                }
                FilteredPiece::CombiningMark(mark) => {
                    guard.advance_mark(*mark);
                }
                FilteredPiece::SyncBegin => {
                    guard.begin_sync();
                }
                FilteredPiece::SyncEnd => guard.end_sync(),
            }
        }
        if budget_start.elapsed() >= LOCK_BUDGET {
            MutexGuard::unlock_fair(guard);
            guard = shared.screen.lock();
            budget_start = Instant::now();
        }
    }
    let held = guard.sync_held();
    drop(guard);
    !held
}

fn signal_groups(
    shared: &SharedState,
    controller: &std::os::fd::OwnedFd,
    signal: Signal,
) -> std::io::Result<()> {
    let child = shared.child.lock();
    if child.reaped {
        return Ok(());
    }
    let child_pid = match &shared.peer {
        Peer::Process(child_pid) => *child_pid,
        Peer::Channel { .. } if signal == Signal::CONT => return Ok(()),
        Peer::Channel { input, .. } => return input.close().map_err(std::io::Error::other),
    };
    let own_group = rustix::process::getpgrp();
    let (foreground, mut first_error) = match foreground::foreground_group(controller.as_fd()) {
        Ok(group) => (group.filter(|group| *group != child_pid), None),
        Err(error) => (None, Some(std::io::Error::other(error))),
    };
    for group in [foreground, Some(child_pid)].into_iter().flatten() {
        if group != own_group {
            match kill_process_group(group, signal) {
                Ok(()) | Err(rustix::io::Errno::SRCH) => {}
                Err(rustix::io::Errno::PERM) if child.ended.is_some() => {}
                Err(error) => {
                    first_error.get_or_insert_with(|| error.into());
                }
            }
        }
    }
    match first_error {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

fn log_failure<E: std::fmt::Display>(step: &'static str, outcome: Result<(), E>) {
    if let Err(error) = outcome {
        tracing::warn!(%error, step, "a step of ending a terminal failed");
    }
}

struct IoLifetime {
    shared: Arc<SharedState>,
    controller: Arc<std::os::fd::OwnedFd>,
    escalated: bool,
}

impl Drop for IoLifetime {
    fn drop(&mut self) {
        log_failure("poller", self.shared.poller.delete(self.controller.as_fd()));
        self.shared.controller.lock().take();
        self.shared.closing.store(true, Ordering::Release);
        *self.shared.input.lock() = crate::input::InputQueue::default();
        if let Some(size) = self.shared.resize.lock().take() {
            self.shared.screen.lock().resize(size);
        }
        log_failure("signal", signal_groups(&self.shared, &self.controller, Signal::HUP));
        log_failure("signal", signal_groups(&self.shared, &self.controller, Signal::CONT));
        if !self.escalated && self.shared.child.lock().ended.is_none() {
            std::thread::sleep(TERMINAL_CLOSE_GRACE);
            log_failure("signal", signal_groups(&self.shared, &self.controller, Signal::KILL));
        }
        self.shared.child.lock().io_finished = true;
        self.shared.io_finished.notify_all();
        notify(&self.shared);
    }
}

fn reader_loop(lifetime: &mut IoLifetime) -> std::io::Result<()> {
    let shared = &lifetime.shared;
    let controller = lifetime.controller.as_fd();
    unsafe { shared.poller.add(&controller, polling::Event::readable(0)) }?;
    let mut buffer = [0_u8; READ_BYTES];
    let mut events = polling::Events::new();
    let mut close_deadline = None;
    let mut drain_deadline = None;
    let mut last_resize: Option<Instant> = None;
    let mut last_redraw: Option<Instant> = None;
    let mut redraw_pending = false;
    loop {
        if shared.closing.load(Ordering::Acquire) && close_deadline.is_none() {
            log_failure("signal", signal_groups(shared, &lifetime.controller, Signal::HUP));
            log_failure("signal", signal_groups(shared, &lifetime.controller, Signal::CONT));
            let grace = if shared.force_close.load(Ordering::Acquire) {
                Duration::ZERO
            } else {
                TERMINAL_CLOSE_GRACE
            };
            close_deadline = Some(Instant::now() + grace);
        }
        if close_deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            log_failure("signal", signal_groups(shared, &lifetime.controller, Signal::KILL));
            lifetime.escalated = true;
            return Ok(());
        }
        if last_resize.is_none_or(|last| last.elapsed() >= RESIZE_INTERVAL)
            && let Some(size) = shared.resize.lock().take()
        {
            match &shared.peer {
                Peer::Process(_) => pty::resize_pty(controller, size),
                Peer::Channel { sizes, .. } => {
                    sizes.send(size).map_err(|_| Error::Terminal { reason: TerminalError::Ended })
                }
            }
            .map_err(std::io::Error::other)?;
            shared.screen.lock().resize(size);
            last_resize = Some(Instant::now());
            notify(shared);
        }
        let ended = shared.child.lock().ended.is_some();
        if ended
            && Instant::now()
                >= *drain_deadline.get_or_insert_with(|| Instant::now() + TERMINAL_CLOSE_GRACE)
        {
            return Ok(());
        }
        match retry_on_intr(|| rustix::io::read(controller, &mut buffer)) {
            Ok(0) | Err(rustix::io::Errno::IO) => return Ok(()),
            Ok(count) => {
                if close_deadline.is_none() {
                    let changed = feed(shared, &buffer[..count]);
                    let (replies, bell) = {
                        let mut screen = shared.screen.lock();
                        (screen.take_replies(), screen.take_bell())
                    };
                    shared.input.lock().reply(replies);
                    if bell {
                        shared.pending_bell.store(true, Ordering::Release);
                    }
                    redraw_pending |= changed || bell;
                }
            }
            Err(rustix::io::Errno::AGAIN) if ended && close_deadline.is_none() => return Ok(()),
            Err(rustix::io::Errno::AGAIN) => {}
            Err(error) => return Err(error.into()),
        }
        if redraw_pending && last_redraw.is_none_or(|last| last.elapsed() >= REDRAW_INTERVAL) {
            notify(shared);
            last_redraw = Some(Instant::now());
            redraw_pending = false;
        }
        if !ended && close_deadline.is_none() {
            shared.input.lock().write(controller)?;
        }
        let sync_released = {
            let mut screen = shared.screen.lock();
            screen.sync_wait().is_some() && !screen.sync_held()
        };
        if sync_released {
            notify(shared);
        }
        let writable = !shared.input.lock().is_empty() && close_deadline.is_none() && !ended;
        shared.poller.modify(controller, polling::Event::new(0, true, writable))?;
        events.clear();
        let resize_deadline = if shared.resize.lock().is_some() {
            last_resize.map(|last| last + RESIZE_INTERVAL)
        } else {
            None
        };
        let sync_wait = shared.screen.lock().sync_wait();
        let redraw_deadline =
            last_redraw.filter(|_| redraw_pending).map(|last| last + REDRAW_INTERVAL);
        let timeout = [close_deadline, drain_deadline, resize_deadline, redraw_deadline]
            .into_iter()
            .flatten()
            .map(|deadline| deadline.saturating_duration_since(Instant::now()))
            .chain(sync_wait)
            .min();
        match shared.poller.wait(&mut events, timeout) {
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
}

fn end_channel(shared: &SharedState, reason: SessionEndReason) {
    shared.child.lock().ended = Some(reason);
    notify(shared);
    log_failure("poller", shared.poller.notify());
    let mut child = shared.child.lock();
    while !child.io_finished {
        shared.io_finished.wait(&mut child);
    }
    child.reaped = true;
    drop(child);
    notify(shared);
}

fn waiter_loop(shared: &SharedState, child_pid: Pid) {
    let status = retry_on_intr(|| {
        waitid(WaitId::Pid(child_pid), WaitIdOptions::EXITED | WaitIdOptions::NOWAIT)
    });
    let mut child = shared.child.lock();
    child.ended = Some(match status {
        Ok(Some(status)) => match (status.exit_status(), status.terminating_signal()) {
            (Some(code), _) => SessionEndReason::Exited { code },
            (_, Some(signal)) => SessionEndReason::Signaled { signal },
            _ => SessionEndReason::Failed { kind: std::io::ErrorKind::InvalidData },
        },
        Ok(None) => SessionEndReason::Failed { kind: std::io::ErrorKind::InvalidData },
        Err(error) => {
            child.reaped = true;
            SessionEndReason::Failed { kind: std::io::Error::from(error).kind() }
        }
    });
    drop(child);
    notify(shared);
    log_failure("poller", shared.poller.notify());
    let mut child = shared.child.lock();
    while !child.io_finished {
        shared.io_finished.wait(&mut child);
    }
    match retry_on_intr(|| waitid(WaitId::Pid(child_pid), WaitIdOptions::EXITED)) {
        Ok(Some(_)) => {}
        Ok(None) => {
            child.ended = Some(SessionEndReason::Failed { kind: std::io::ErrorKind::InvalidData })
        }
        Err(error) => {
            child.ended =
                Some(SessionEndReason::Failed { kind: std::io::Error::from(error).kind() })
        }
    }
    child.reaped = true;
    drop(child);
    notify(shared);
}

fn start_reader(
    shared: &Arc<SharedState>,
    controller: &Arc<std::os::fd::OwnedFd>,
) -> std::io::Result<std::thread::JoinHandle<()>> {
    let shared = Arc::clone(shared);
    let controller = Arc::clone(controller);
    std::thread::Builder::new().spawn(move || {
        let mut lifetime = IoLifetime { shared, controller, escalated: false };
        if reader_loop(&mut lifetime).is_err() {
            lifetime.shared.closing.store(true, Ordering::Release);
            notify(&lifetime.shared);
        }
    })
}

pub struct ClosingSession {
    shared: Arc<SharedState>,
}

impl ClosingSession {
    pub fn is_finished(&self) -> bool {
        self.shared.child.lock().reaped
    }

    pub async fn wait(&self) {
        while !self.is_finished() {
            let notified = self.shared.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.is_finished() {
                return;
            }
            notified.await;
        }
    }
}

pub struct Session {
    shared: Arc<SharedState>,
}

impl Session {
    pub fn spawn(request: SpawnRequest) -> Result<Self, Error> {
        let resolved = match &request.shell {
            Some(path) => shell::resolve_explicit_shell(path)?,
            None => shell::resolve_login_shell()?,
        };
        Self::spawn_resolved(request, resolved)
    }

    fn spawn_resolved(
        request: SpawnRequest,
        resolved_shell: shell::ResolvedShell,
    ) -> Result<Self, Error> {
        let size = validate_grid_size(request.size)?;
        let directory = validate_directory(&request.directory, request.agent_folder)?;
        let pty_pair = pty::open_pty()?;
        let flags = rustix::fs::fcntl_getfl(&pty_pair.controller)
            .map_err(|error| io_error("nonblocking", error.into()))?;
        rustix::fs::fcntl_setfl(&pty_pair.controller, flags | rustix::fs::OFlags::NONBLOCK)
            .map_err(|error| io_error("nonblocking", error.into()))?;
        let poller = polling::Poller::new().map_err(|error| io_error("poller", error))?;
        let child = pty::spawn_child(
            &pty_pair,
            &resolved_shell,
            &directory,
            request.environment.into_iter(),
            request.descriptor_limit,
            size,
        )?;
        let controller = Arc::new(pty_pair.controller);
        let child_pid = Pid::from_child(&child);
        drop(child);
        let shared = Arc::new(SharedState {
            screen: Mutex::new(Screen::new(size)),
            controller: Mutex::new(Some(Arc::clone(&controller))),
            input: Mutex::new(crate::input::InputQueue::default()),
            resize: Mutex::new(None),
            poller,
            peer: Peer::Process(child_pid),
            child: Mutex::new(ChildState { ended: None, io_finished: false, reaped: false }),
            io_finished: parking_lot::Condvar::new(),
            notify: tokio::sync::Notify::new(),
            closing: AtomicBool::new(false),
            updated: AtomicBool::new(false),
            handles: std::sync::atomic::AtomicUsize::new(1),
            pending_bell: AtomicBool::new(false),
            directory,
            force_close: AtomicBool::new(false),
        });
        let reader = start_reader(&shared, &controller);
        let reader = match reader {
            Ok(reader) => reader,
            Err(error) => {
                let lifetime =
                    IoLifetime { shared: Arc::clone(&shared), controller, escalated: true };
                log_failure(
                    "signal",
                    signal_groups(&lifetime.shared, &lifetime.controller, Signal::KILL),
                );
                drop(lifetime);
                waiter_loop(&shared, child_pid);
                return Err(Error::Terminal {
                    reason: TerminalError::Spawn { operation: "reader_thread", kind: error.kind() },
                });
            }
        };
        if let Err(error) = std::thread::Builder::new().spawn({
            let shared = Arc::clone(&shared);
            move || waiter_loop(&shared, child_pid)
        }) {
            shared.force_close.store(true, Ordering::Release);
            shared.closing.store(true, Ordering::Release);
            log_failure("poller", shared.poller.notify());
            if reader.join().is_err() {
                tracing::warn!("the terminal reader thread ended with a panic");
            }
            waiter_loop(&shared, child_pid);
            return Err(Error::Terminal {
                reason: TerminalError::Spawn { operation: "waiter_thread", kind: error.kind() },
            });
        }
        Ok(Self { shared })
    }

    pub fn attach(
        size: GridSize,
        directory: PathBuf,
        output: Box<dyn ChannelOutput>,
        input: Arc<dyn ChannelInput>,
    ) -> Result<Self, Error> {
        let size = validate_grid_size(size)?;
        let failed = |error| io_error("channel", error);
        let (local, remote) = std::os::unix::net::UnixStream::pair().map_err(failed)?;
        local.set_nonblocking(true).map_err(failed)?;
        let keys = remote.try_clone().map_err(failed)?;
        let poller = polling::Poller::new().map_err(|error| io_error("poller", error))?;
        input.resize(size)?;
        let (sizes, later_sizes) = std::sync::mpsc::channel();
        let controller = Arc::new(std::os::fd::OwnedFd::from(local));
        let shared = Arc::new(SharedState {
            screen: Mutex::new(Screen::new(size)),
            controller: Mutex::new(Some(Arc::clone(&controller))),
            input: Mutex::new(crate::input::InputQueue::default()),
            resize: Mutex::new(None),
            poller,
            peer: Peer::Channel { input: Arc::clone(&input), sizes },
            child: Mutex::new(ChildState { ended: None, io_finished: false, reaped: false }),
            io_finished: parking_lot::Condvar::new(),
            notify: tokio::sync::Notify::new(),
            closing: AtomicBool::new(false),
            updated: AtomicBool::new(false),
            handles: std::sync::atomic::AtomicUsize::new(1),
            pending_bell: AtomicBool::new(false),
            directory,
            force_close: AtomicBool::new(true),
        });
        let session = Self { shared: Arc::clone(&shared) };
        start_reader(&shared, &controller).map_err(failed)?;
        let resizing = Arc::clone(&input);
        std::thread::Builder::new()
            .spawn(move || channel::forward_sizes(later_sizes, resizing))
            .map_err(failed)?;
        std::thread::Builder::new()
            .spawn(move || channel::forward_input(keys, input))
            .map_err(failed)?;
        std::thread::Builder::new()
            .spawn(move || end_channel(&shared, channel::forward_output(output, remote)))
            .map_err(failed)?;
        Ok(session)
    }

    pub fn runs_in_channel(&self) -> bool {
        matches!(self.shared.peer, Peer::Channel { .. })
    }

    fn ensure_running(&self) -> Result<(), Error> {
        if self.shared.closing.load(Ordering::Acquire) || self.shared.child.lock().ended.is_some() {
            return Err(Error::Terminal { reason: TerminalError::Ended });
        }
        Ok(())
    }

    pub fn resize(&self, size: GridSize) -> Result<(), Error> {
        let size = validate_grid_size(size)?;
        if self.shared.closing.load(Ordering::Acquire) || self.shared.child.lock().ended.is_some() {
            self.shared.screen.lock().resize(size);
            notify(&self.shared);
            return Ok(());
        }
        *self.shared.resize.lock() = Some(size);
        self.shared.poller.notify().map_err(|error| io_error("wake_resize", error))?;
        Ok(())
    }

    pub fn set_palette(&self, palette: crate::screen::TerminalPalette) {
        self.shared.screen.lock().set_palette(palette);
        notify(&self.shared);
    }

    pub fn send_text(&self, text: &str, ask_multiline: bool) -> Result<(), Error> {
        self.ensure_running()?;
        validate_input_size(text)?;
        let sanitized = paste::sanitize_paste(text);
        if paste::typed_text_needs_confirmation(&sanitized, ask_multiline) {
            return Err(Error::Terminal { reason: TerminalError::TextRequiresConfirmation });
        }
        write_raw(&self.shared, sanitized.as_bytes())
    }

    pub fn running_program(&self) -> Result<Option<String>, Error> {
        let Peer::Process(child_pid) = self.shared.peer else {
            return Ok(None);
        };
        let controller = self.shared.controller.lock().clone();
        let Some(controller) = controller else {
            return Ok(None);
        };
        let ended_or_closing = {
            let child = self.shared.child.lock();
            child.ended.is_some() || self.shared.closing.load(Ordering::Acquire)
        };
        if ended_or_closing {
            return Ok(None);
        }
        let group = foreground::foreground_group(controller.as_fd())?;
        let Some(group) = group else {
            return Ok(None);
        };
        if group == child_pid {
            return Ok(None);
        }
        foreground::group_process_name(group)
    }

    pub fn working_directory(&self) -> Result<PathBuf, Error> {
        let controller = self.shared.controller.lock().clone();
        let (Some(_controller), Peer::Process(child_pid)) = (controller, &self.shared.peer) else {
            return Ok(self.shared.directory.clone());
        };
        let unavailable = {
            let child = self.shared.child.lock();
            child.ended.is_some() || child.reaped
        };
        if unavailable {
            return Ok(self.shared.directory.clone());
        }
        foreground::process_working_directory(*child_pid)
            .ok_or_else(|| io_error("working_directory", std::io::ErrorKind::NotFound.into()))
    }

    pub fn send_key(&self, key: KeyPress) -> Result<KeyOutcome, Error> {
        self.ensure_running()?;
        let mode = self.shared.screen.lock().mode();
        match keys::encode_key(&key, &mode) {
            Some(bytes) => {
                write_raw(&self.shared, &bytes)?;
                Ok(KeyOutcome::Written)
            }
            None => Ok(KeyOutcome::Ignored),
        }
    }

    pub fn send_mouse(&self, report: MouseReport) -> Result<KeyOutcome, Error> {
        self.ensure_running()?;
        let mode = self.shared.screen.lock().mode();
        match keys::encode_mouse(report, &mode) {
            Some(bytes) => {
                write_raw(&self.shared, &bytes)?;
                Ok(KeyOutcome::Written)
            }
            None => Ok(KeyOutcome::Ignored),
        }
    }

    pub fn scroll(&self, amount: ScrollBy) -> Result<(), Error> {
        let mode = self.shared.screen.lock().mode();
        if let ScrollBy::Lines(lines) = amount
            && mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL)
            && self.ensure_running().is_ok()
        {
            return self.scroll_with_arrows(lines, &mode);
        }
        self.shared.screen.lock().scroll(amount);
        notify(&self.shared);
        Ok(())
    }

    fn scroll_with_arrows(&self, lines: i32, mode: &TermMode) -> Result<(), Error> {
        let code = if lines > 0 { KeyCode::Up } else { KeyCode::Down };
        let arrow = KeyPress { code, modifiers: KeyModifiers::default() };
        let Some(bytes) = keys::encode_key(&arrow, mode) else {
            return Ok(());
        };
        let count = lines.unsigned_abs().min(MAX_ALTERNATE_SCROLL_LINES);
        write_raw(&self.shared, &bytes.repeat(count as usize))
    }

    pub fn select(&self, change: SelectionChange) -> Result<(), Error> {
        self.shared.screen.lock().select(change);
        notify(&self.shared);
        Ok(())
    }

    pub fn selected_text(&self) -> Option<String> {
        self.shared.screen.lock().selected_text()
    }

    pub fn paste(
        &self,
        text: &str,
        ask_multiline: bool,
    ) -> Result<Option<crate::paste::PastePreview>, Error> {
        self.ensure_running()?;
        validate_input_size(text)?;
        let sanitized = paste::sanitize_paste(text);
        match paste::needs_confirmation(&sanitized, ask_multiline) {
            Some(preview) => {
                if paste::exceeds_preview_limit(&sanitized) {
                    return Err(Error::Terminal { reason: TerminalError::PasteTooLarge });
                }
                Ok(Some(preview))
            }
            None => {
                self.write_paste(&sanitized)?;
                Ok(None)
            }
        }
    }

    pub fn paste_confirmed(&self, text: &str) -> Result<(), Error> {
        self.ensure_running()?;
        validate_input_size(text)?;
        let sanitized = paste::sanitize_paste(text);
        self.write_paste(&sanitized)
    }

    fn write_paste(&self, sanitized: &str) -> Result<(), Error> {
        let bracketed = self
            .shared
            .screen
            .lock()
            .mode()
            .contains(alacritty_terminal::term::TermMode::BRACKETED_PASTE);
        let bytes = paste::encode_paste(sanitized, bracketed);
        write_raw(&self.shared, &bytes)
    }

    pub fn find(
        &self,
        query: &str,
        direction: FindDirection,
        from: Option<FindHit>,
    ) -> Result<Option<FindHit>, Error> {
        if query.is_empty() || query.chars().count() > MAX_SEARCH_QUERY_CHARS {
            return Err(Error::Terminal { reason: TerminalError::InvalidSearch });
        }
        let (top, bottom, start_generation, reflow_epoch) = {
            let screen = self.shared.screen.lock();
            (
                screen.topmost_line(),
                screen.bottommost_line(),
                screen.scroll_generation(),
                screen.reflow_epoch(),
            )
        };
        let lines: Vec<i32> = match direction {
            FindDirection::Forward => (top..=bottom).collect(),
            FindDirection::Backward => (top..=bottom).rev().collect(),
        };
        let start = from.filter(|hit| hit.reflow_epoch == reflow_epoch).map(|hit| {
            let shift = start_generation.saturating_sub(hit.generation) as i32;
            (hit.line - shift, hit.start_column)
        });
        for wrapped in [false, true] {
            if wrapped && start.is_none() {
                break;
            }
            for batch in lines.chunks(SEARCH_BATCH_LINES) {
                let screen = self.shared.screen.lock();
                let drift = screen.scroll_generation().saturating_sub(start_generation) as i32;
                for &line in batch {
                    let hits = screen.find_in_line(query, line - drift);
                    let mut hits = hits.into_iter().filter(|hit| {
                        let point = (hit.line + drift, hit.start_column);
                        match (start, direction, wrapped) {
                            (None, _, _) => true,
                            (Some(start), FindDirection::Forward, false) => point > start,
                            (Some(start), FindDirection::Forward, true) => point <= start,
                            (Some(start), FindDirection::Backward, false) => point < start,
                            (Some(start), FindDirection::Backward, true) => point >= start,
                        }
                    });
                    let hit = match direction {
                        FindDirection::Forward => hits.next(),
                        FindDirection::Backward => hits.next_back(),
                    };
                    if hit.is_some() {
                        return Ok(hit);
                    }
                }
                MutexGuard::unlock_fair(screen);
            }
        }
        Ok(None)
    }

    pub fn search_summary(
        &self,
        query: &str,
        current: Option<FindHit>,
    ) -> Result<(Option<usize>, usize), Error> {
        if query.is_empty() || query.chars().count() > MAX_SEARCH_QUERY_CHARS {
            return Err(Error::Terminal { reason: TerminalError::InvalidSearch });
        }
        let (top, bottom, current_generation, reflow_epoch) = {
            let screen = self.shared.screen.lock();
            (
                screen.topmost_line(),
                screen.bottommost_line(),
                screen.scroll_generation(),
                screen.reflow_epoch(),
            )
        };
        let shifted_current = current.filter(|hit| hit.reflow_epoch == reflow_epoch).map(|hit| {
            let shift = current_generation.saturating_sub(hit.generation) as i32;
            FindHit { line: hit.line - shift, ..hit }
        });
        let lines: Vec<i32> = (top..=bottom).collect();
        let mut total = 0;
        let mut position = None;
        for batch in lines.chunks(SEARCH_BATCH_LINES) {
            let screen = self.shared.screen.lock();
            let drift = screen.scroll_generation().saturating_sub(current_generation) as i32;
            for &line in batch {
                for hit in screen.find_in_line(query, line - drift) {
                    let shifted_hit = FindHit { line: hit.line + drift, ..hit };
                    if position.is_none() && shifted_current == Some(shifted_hit) {
                        position = Some(total);
                    }
                    total += 1;
                }
            }
            MutexGuard::unlock_fair(screen);
        }
        Ok((position, total))
    }

    pub fn links_in_line(&self, line: i32) -> Vec<TerminalLink> {
        let mut links = self.shared.screen.lock().links_in_line(line);
        if self.runs_in_channel() {
            links.retain(|link| matches!(link.kind, TerminalLinkKind::WebAddress(_)));
        }
        links
    }

    pub fn snapshot(&self, reuse: &mut ScreenSnapshot) {
        self.shared.screen.lock().snapshot(reuse);
    }

    pub fn change(&self) -> SessionChange {
        let child = self.shared.child.lock();
        SessionChange {
            screen_updated: self.shared.updated.swap(false, Ordering::AcqRel),
            bell: self.shared.pending_bell.swap(false, Ordering::SeqCst),
            ended: child.ended,
            drained: child.io_finished,
        }
    }

    pub async fn changed(&self) {
        self.shared.notify.notified().await;
    }

    pub fn is_ended(&self) -> bool {
        self.shared.child.lock().ended.is_some()
    }

    pub fn is_reaped(&self) -> bool {
        self.shared.child.lock().reaped
    }

    pub fn close(&self) -> ClosingSession {
        if !self.shared.closing.swap(true, Ordering::SeqCst) {
            if let Peer::Channel { input, .. } = &self.shared.peer {
                log_failure("channel", input.close());
            }
            log_failure("poller", self.shared.poller.notify());
        }
        ClosingSession { shared: Arc::clone(&self.shared) }
    }
}

impl Clone for Session {
    fn clone(&self) -> Self {
        self.shared.handles.fetch_add(1, Ordering::Relaxed);
        Self { shared: Arc::clone(&self.shared) }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if self.shared.handles.fetch_sub(1, Ordering::AcqRel) == 1 {
            self.close();
        }
    }
}
