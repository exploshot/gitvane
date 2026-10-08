use std::ffi::CString;
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::Write;
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use providers_remote::SshStderrTail;
use serde::Serialize;
use shared_errors::{RemoteConnectError as Error, RemoteConnectPhase as Phase};
use shared_types::remote_connect::{
    RemoteLossCause, RemoteLossLimit, RemoteLossSide, RemoteLossTail,
};

pub const SSH_FAILURE_EXIT_CODE: i32 = 255;
pub const TAIL_TEXT_BYTES: usize = 16 * 1024;
pub const LOG_DIRECTORY_NAME: &str = "logs";
pub const LOG_FILE_NAME: &str = "remote-connection-loss.log";
pub const DEFAULT_ROTATION: RotationPolicy =
    RotationPolicy { max_file_bytes: 256 * 1024, rotated_files: 3 };
const LOG_DIRECTORY_MODE: u32 = 0o700;
const LOG_FILE_MODE: u32 = 0o600;
const RECORD_SEPARATOR: u8 = b'\n';
const REPLACEMENT: char = '\u{fffd}';
const RESOLVE_DIRECTORY: &str = "resolve_remote_loss_log_directory";
const CREATE_DIRECTORY: &str = "create_remote_loss_log_directory";
const SECURE_DIRECTORY: &str = "secure_remote_loss_log_directory";
const OPEN_FILE: &str = "open_remote_loss_log";
const SECURE_FILE: &str = "secure_remote_loss_log";
const INSPECT_FILE: &str = "inspect_remote_loss_log";
const WRITE_FILE: &str = "write_remote_loss_log";
const ROTATE_FILE: &str = "rotate_remote_loss_log";
const ENCODE_RECORD: &str = "encode_remote_loss_record";
const READ_CLOCK: &str = "read_remote_loss_clock";
const RECORD_EXCEEDS_FILE: &str = "remote loss record exceeds the log file limit";

#[derive(Clone, Debug)]
pub struct ProcessEvidence {
    pub exited: bool,
    pub exit_code: Option<i32>,
    pub stderr: SshStderrTail,
}

#[derive(Clone, Debug)]
pub struct RemoteLossEvidence {
    pub tunnel: ProcessEvidence,
    pub launcher: ProcessEvidence,
    pub client_limit: Option<RemoteLossLimit>,
}

pub fn classify_loss(evidence: &RemoteLossEvidence) -> RemoteLossCause {
    let (side, exit_code) = if evidence.tunnel.exited {
        (RemoteLossSide::TunnelSsh, evidence.tunnel.exit_code)
    } else if evidence.launcher.exited {
        let side = match evidence.launcher.exit_code {
            Some(SSH_FAILURE_EXIT_CODE) => RemoteLossSide::LauncherSsh,
            _ => RemoteLossSide::Daemon,
        };
        (side, evidence.launcher.exit_code)
    } else {
        (RemoteLossSide::WebSocket, None)
    };
    RemoteLossCause {
        side,
        limit: evidence.client_limit,
        exit_code,
        tunnel_stderr: loss_tail(&evidence.tunnel.stderr),
        launcher_stderr: loss_tail(&evidence.launcher.stderr),
    }
}

pub fn loss_tail(tail: &SshStderrTail) -> Option<RemoteLossTail> {
    if tail.bytes.is_empty() {
        return None;
    }
    let sanitized: String = String::from_utf8_lossy(&tail.bytes)
        .chars()
        .map(|character| {
            if (character.is_control() && character != '\n' && character != '\t')
                || is_bidi_control(character)
            {
                REPLACEMENT
            } else {
                character
            }
        })
        .collect();
    let mut start = sanitized.len().saturating_sub(TAIL_TEXT_BYTES);
    while !sanitized.is_char_boundary(start) {
        start += 1;
    }
    Some(RemoteLossTail {
        truncated: tail.truncated || start > 0,
        text: sanitized[start..].to_owned(),
    })
}

fn is_bidi_control(character: char) -> bool {
    matches!(character, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

#[derive(Clone, Copy, Debug)]
pub struct RotationPolicy {
    pub max_file_bytes: u64,
    pub rotated_files: usize,
}

#[derive(Clone, Debug)]
enum LogDirectory {
    AppData,
    Fixed(PathBuf),
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LossRecord<'a> {
    recorded_at_unix_ms: u64,
    session_id: &'a str,
    cause: &'a RemoteLossCause,
}

pub struct RemoteLossLog {
    directory: LogDirectory,
    policy: RotationPolicy,
    writer: Mutex<()>,
}

impl Default for RemoteLossLog {
    fn default() -> Self {
        Self { directory: LogDirectory::AppData, policy: DEFAULT_ROTATION, writer: Mutex::new(()) }
    }
}

impl RemoteLossLog {
    pub fn at(directory: PathBuf, policy: RotationPolicy) -> Self {
        Self { directory: LogDirectory::Fixed(directory), policy, writer: Mutex::new(()) }
    }

    pub fn record(&self, session_id: &str, cause: &RemoteLossCause) -> Result<(), Error> {
        let mut line = serde_json::to_vec(&LossRecord {
            recorded_at_unix_ms: unix_millis()?,
            session_id,
            cause,
        })
        .map_err(|error| io(ENCODE_RECORD, std::io::Error::other(error)))?;
        line.push(RECORD_SEPARATOR);
        let line_bytes = u64::try_from(line.len())
            .map_err(|error| io(ENCODE_RECORD, std::io::Error::other(error)))?;
        if line_bytes > self.policy.max_file_bytes {
            return Err(io(WRITE_FILE, std::io::Error::other(RECORD_EXCEEDS_FILE)));
        }
        let _exclusive = self.writer.lock().map_err(|_| Error::SupervisorStopped)?;
        let directory = self.resolve_directory()?;
        DirBuilder::new()
            .recursive(true)
            .mode(LOG_DIRECTORY_MODE)
            .create(&directory)
            .map_err(|error| io(CREATE_DIRECTORY, error))?;
        let directory_handle = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&directory)
            .map_err(|error| io(SECURE_DIRECTORY, error))?;
        directory_handle
            .set_permissions(fs::Permissions::from_mode(LOG_DIRECTORY_MODE))
            .map_err(|error| io(SECURE_DIRECTORY, error))?;
        let mut file = Self::open_file(&directory_handle)?;
        let current_bytes = file.metadata().map_err(|error| io(INSPECT_FILE, error))?.len();
        if current_bytes.saturating_add(line_bytes) > self.policy.max_file_bytes {
            drop(file);
            self.rotate(&directory)?;
            file = Self::open_file(&directory_handle)?;
        }
        file.write_all(&line).map_err(|error| io(WRITE_FILE, error))
    }

    fn open_file(directory: &fs::File) -> Result<fs::File, Error> {
        let name = CString::new(LOG_FILE_NAME)
            .map_err(|error| io(OPEN_FILE, std::io::Error::other(error)))?;
        let descriptor = unsafe {
            libc::openat(
                directory.as_raw_fd(),
                name.as_ptr(),
                libc::O_WRONLY
                    | libc::O_CREAT
                    | libc::O_APPEND
                    | libc::O_NOFOLLOW
                    | libc::O_CLOEXEC,
                LOG_FILE_MODE,
            )
        };
        if descriptor < 0 {
            return Err(io(OPEN_FILE, std::io::Error::last_os_error()));
        }
        let file = unsafe { fs::File::from_raw_fd(descriptor) };
        file.set_permissions(fs::Permissions::from_mode(LOG_FILE_MODE))
            .map_err(|error| io(SECURE_FILE, error))?;
        Ok(file)
    }

    fn resolve_directory(&self) -> Result<PathBuf, Error> {
        match &self.directory {
            LogDirectory::Fixed(directory) => Ok(directory.clone()),
            LogDirectory::AppData => workspace_runtime::app_data::app_data_dir()
                .map(|root| root.join(LOG_DIRECTORY_NAME))
                .map_err(|error| io(RESOLVE_DIRECTORY, std::io::Error::other(error))),
        }
    }

    fn rotate(&self, directory: &Path) -> Result<(), Error> {
        if self.policy.rotated_files == 0 {
            return remove_if_present(&directory.join(LOG_FILE_NAME));
        }
        remove_if_present(&rotated(directory, self.policy.rotated_files))?;
        for index in (1..self.policy.rotated_files).rev() {
            rename_if_present(&rotated(directory, index), &rotated(directory, index + 1))?;
        }
        rename_if_present(&directory.join(LOG_FILE_NAME), &rotated(directory, 1))
    }
}

pub fn rotated(directory: &Path, index: usize) -> PathBuf {
    directory.join(format!("{LOG_FILE_NAME}.{index}"))
}

fn remove_if_present(path: &Path) -> Result<(), Error> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(io(ROTATE_FILE, error)),
    }
}

fn rename_if_present(from: &Path, to: &Path) -> Result<(), Error> {
    match fs::rename(from, to) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(io(ROTATE_FILE, error)),
    }
}

fn unix_millis() -> Result<u64, Error> {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| io(READ_CLOCK, std::io::Error::other(error)))?;
    u64::try_from(elapsed.as_millis()).map_err(|error| io(READ_CLOCK, std::io::Error::other(error)))
}

fn io(operation: &'static str, source: std::io::Error) -> Error {
    Error::Io { phase: Phase::Shutdown, operation, source }
}
