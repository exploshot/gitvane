use std::os::fd::AsFd;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use parking_lot::{Mutex, MutexGuard};
use rustix::io::retry_on_intr;
use rustix::process::{Pid, Signal, WaitId, WaitIdOptions, kill_process_group, waitid};
use shared_errors::{Error, TerminalError};

use crate::foreground;
use crate::guard::FilteredPiece;
use crate::keys::{self, KeyOutcome, KeyPress, MouseReport, ScrollBy, SelectionChange};
use crate::limits::{
    ADVANCE_BYTES, LOCK_BUDGET, MAX_COLUMNS, MAX_ROWS, MAX_SEARCH_QUERY_BYTES, MIN_COLUMNS,
    MIN_ROWS, TERMINAL_CLOSE_GRACE,
};
use crate::links::TerminalLink;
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

fn clamp_grid_size(size: GridSize) -> GridSize {
    GridSize {
        columns: size.columns.clamp(MIN_COLUMNS, MAX_COLUMNS),
        rows: size.rows.clamp(MIN_ROWS, MAX_ROWS),
        cell_width: size.cell_width.max(1),
        cell_height: size.cell_height.max(1),
    }
}

#[derive(Debug, Clone)]
pub struct SpawnRequest {
    pub directory: PathBuf,
    pub size: GridSize,
    pub descriptor_limit: Option<u64>,
    pub environment: Vec<(String, String)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionEndReason {
    Exited { code: i32 },
    Signaled { signal: i32 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SessionChange {
    pub screen_updated: bool,
    pub bell: bool,
    pub ended: Option<SessionEndReason>,
}

struct SharedState {
    screen: Mutex<Screen>,
    controller: std::os::fd::OwnedFd,
    write_lock: Mutex<()>,
    child_pid: Pid,
    notify: tokio::sync::Notify,
    ended: Mutex<Option<SessionEndReason>>,
    closing: AtomicBool,
    pending_bell: AtomicBool,
}

fn directory_error(operation: &'static str, kind: std::io::ErrorKind) -> Error {
    Error::Terminal { reason: TerminalError::DirectoryUnavailable { operation, kind } }
}

fn validate_directory(path: &Path) -> Result<PathBuf, Error> {
    let canonical = std::fs::canonicalize(path)
        .map_err(|error| directory_error("canonicalize", error.kind()))?;
    let refused = canonical
        .components()
        .any(|component| component.as_os_str() == git_engine::AGENT_WORKTREE_DIRECTORY);
    if refused {
        return Err(directory_error("agent_worktree", std::io::ErrorKind::PermissionDenied));
    }
    Ok(canonical)
}

fn write_raw(shared: &SharedState, bytes: &[u8]) -> Result<(), Error> {
    if bytes.is_empty() {
        return Ok(());
    }
    let _hold = shared.write_lock.lock();
    let mut remaining = bytes;
    while !remaining.is_empty() {
        let written = retry_on_intr(|| rustix::io::write(shared.controller.as_fd(), remaining))
            .map_err(|error| Error::Terminal {
                reason: TerminalError::Pty {
                    operation: "write",
                    kind: std::io::Error::from(error).kind(),
                },
            })?;
        if written == 0 {
            break;
        }
        remaining = &remaining[written..];
    }
    Ok(())
}

fn schedule_sync_release(shared: Arc<SharedState>) {
    std::thread::spawn(move || {
        let wait = shared.screen.lock().sync_wait();
        if let Some(duration) = wait {
            std::thread::sleep(duration);
        }
        let released = !shared.screen.lock().sync_held();
        if released {
            shared.notify.notify_waiters();
        }
    });
}

fn feed(shared: &Arc<SharedState>, raw: &[u8]) -> bool {
    let pieces = shared.screen.lock().filter(raw);
    let mut guard = shared.screen.lock();
    let mut budget_start = Instant::now();
    let mut sync_began = false;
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
                sync_began = true;
            }
            FilteredPiece::SyncEnd => guard.end_sync(),
        }
    }
    let held = guard.sync_held();
    drop(guard);
    if held {
        if sync_began {
            schedule_sync_release(Arc::clone(shared));
        }
        false
    } else {
        true
    }
}

fn reader_loop(shared: Arc<SharedState>) {
    let mut buffer = [0_u8; 65_536];
    loop {
        let read_result =
            retry_on_intr(|| rustix::io::read(shared.controller.as_fd(), &mut buffer));
        let read_count = match read_result {
            Ok(0) => break,
            Ok(count) => count,
            Err(_) => break,
        };
        let should_notify = feed(&shared, &buffer[..read_count]);
        let (replies, bell) = {
            let mut screen = shared.screen.lock();
            (screen.take_replies(), screen.take_bell())
        };
        if !replies.is_empty() {
            let _ = write_raw(&shared, &replies);
        }
        if bell {
            shared.pending_bell.store(true, Ordering::SeqCst);
        }
        if should_notify || bell {
            shared.notify.notify_waiters();
        }
    }
}

fn waiter_loop(shared: Arc<SharedState>) {
    let status = waitid(WaitId::Pid(shared.child_pid), WaitIdOptions::EXITED);
    let reason = match status {
        Ok(Some(status)) => match status.exit_status() {
            Some(code) => SessionEndReason::Exited { code },
            None => match status.terminating_signal() {
                Some(signal) => SessionEndReason::Signaled { signal },
                None => SessionEndReason::Exited { code: -1 },
            },
        },
        _ => SessionEndReason::Exited { code: -1 },
    };
    *shared.ended.lock() = Some(reason);
    shared.notify.notify_waiters();
}

fn close_sequence(shared: Arc<SharedState>) {
    let _ = kill_process_group(shared.child_pid, Signal::HUP);
    let _ = kill_process_group(shared.child_pid, Signal::CONT);
    let deadline = Instant::now() + TERMINAL_CLOSE_GRACE;
    while Instant::now() < deadline {
        if shared.ended.lock().is_some() {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    if shared.ended.lock().is_some() {
        return;
    }
    let foreground = match foreground::foreground_pid(shared.controller.as_fd()) {
        Ok(pid) => pid,
        Err(_) => shared.child_pid,
    };
    let _ = kill_process_group(foreground, Signal::KILL);
}

pub struct ClosingSession {
    shared: Arc<SharedState>,
}

impl ClosingSession {
    pub fn is_finished(&self) -> bool {
        self.shared.ended.lock().is_some()
    }

    pub async fn wait(&self) {
        while !self.is_finished() {
            self.shared.notify.notified().await;
        }
    }
}

#[derive(Clone)]
pub struct Session {
    shared: Arc<SharedState>,
}

impl Session {
    pub fn spawn(request: SpawnRequest) -> Result<Self, Error> {
        let size = clamp_grid_size(request.size);
        let directory = validate_directory(&request.directory)?;
        let pty_pair = pty::open_pty()?;
        pty::resize_pty(pty_pair.controller.as_fd(), size)?;
        let resolved_shell = shell::resolve_login_shell()?;
        let child = pty::spawn_child(
            &pty_pair,
            &resolved_shell,
            &directory,
            request.environment.into_iter(),
            request.descriptor_limit,
        )?;
        let raw_pid = i32::try_from(child.id()).map_err(|_| Error::Terminal {
            reason: TerminalError::Spawn {
                operation: "pid",
                kind: std::io::ErrorKind::InvalidData,
            },
        })?;
        let child_pid = Pid::from_raw(raw_pid).ok_or_else(|| Error::Terminal {
            reason: TerminalError::Spawn {
                operation: "pid",
                kind: std::io::ErrorKind::InvalidData,
            },
        })?;
        drop(child);
        let shared = Arc::new(SharedState {
            screen: Mutex::new(Screen::new(size)),
            controller: pty_pair.controller,
            write_lock: Mutex::new(()),
            child_pid,
            notify: tokio::sync::Notify::new(),
            ended: Mutex::new(None),
            closing: AtomicBool::new(false),
            pending_bell: AtomicBool::new(false),
        });
        std::thread::spawn({
            let shared = Arc::clone(&shared);
            move || reader_loop(shared)
        });
        std::thread::spawn({
            let shared = Arc::clone(&shared);
            move || waiter_loop(shared)
        });
        Ok(Self { shared })
    }

    fn ensure_running(&self) -> Result<(), Error> {
        if self.shared.ended.lock().is_some() {
            return Err(Error::Terminal { reason: TerminalError::Ended });
        }
        Ok(())
    }

    pub fn resize(&self, size: GridSize) -> Result<(), Error> {
        self.ensure_running()?;
        let size = clamp_grid_size(size);
        pty::resize_pty(self.shared.controller.as_fd(), size)?;
        self.shared.screen.lock().resize(size);
        Ok(())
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
        self.ensure_running()?;
        self.shared.screen.lock().scroll(amount);
        self.shared.notify.notify_waiters();
        Ok(())
    }

    pub fn select(&self, change: SelectionChange) -> Result<(), Error> {
        self.ensure_running()?;
        self.shared.screen.lock().select(change);
        Ok(())
    }

    pub fn selected_text(&self) -> Option<String> {
        self.shared.screen.lock().selected_text()
    }

    pub fn paste(&self, text: &str) -> Result<Option<crate::paste::PastePreview>, Error> {
        self.ensure_running()?;
        let sanitized = paste::sanitize_paste(text);
        if let Some(preview) = paste::needs_confirmation(&sanitized) {
            return Ok(Some(preview));
        }
        self.write_paste(&sanitized)?;
        Ok(None)
    }

    pub fn paste_confirmed(&self, text: &str) -> Result<(), Error> {
        self.ensure_running()?;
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

    pub fn find(&self, query: &str, direction: FindDirection) -> Option<FindHit> {
        let bounded: String = query.chars().take(MAX_SEARCH_QUERY_BYTES).collect();
        let screen = self.shared.screen.lock();
        let top = screen.topmost_line();
        let bottom = screen.bottommost_line();
        let lines: Vec<i32> = match direction {
            FindDirection::Forward => (top..=bottom).collect(),
            FindDirection::Backward => (top..=bottom).rev().collect(),
        };
        screen.find_in_lines(&bounded, lines.into_iter())
    }

    pub fn links_in_line(&self, line: i32) -> Vec<TerminalLink> {
        self.shared.screen.lock().links_in_line(line)
    }

    pub fn snapshot(&self, reuse: &mut ScreenSnapshot) {
        self.shared.screen.lock().snapshot(reuse);
    }

    pub fn change(&self) -> SessionChange {
        SessionChange {
            screen_updated: true,
            bell: self.shared.pending_bell.swap(false, Ordering::SeqCst),
            ended: *self.shared.ended.lock(),
        }
    }

    pub async fn changed(&self) {
        self.shared.notify.notified().await;
    }

    pub fn is_ended(&self) -> bool {
        self.shared.ended.lock().is_some()
    }

    pub fn close(&self) -> ClosingSession {
        if !self.shared.closing.swap(true, Ordering::SeqCst) {
            let shared = Arc::clone(&self.shared);
            std::thread::spawn(move || close_sequence(shared));
        }
        ClosingSession { shared: Arc::clone(&self.shared) }
    }
}
