use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use shared_errors::{Error, Result};
use shared_types::FeedbackLogPreview;
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::{Event, Metadata, Subscriber};

const LOG_FILE: &str = "gitvane.log";
const ROLLED_FILE: &str = "gitvane.log.1";
const MAX_LOG_FILE_BYTES: u64 = 1024 * 1024;
const MAX_PREVIEW_BYTES: usize = 256 * 1024;
const LOG_IO: &str = "app log file I/O failed";
const LOG_INIT: &str = "app log subscriber could not start";

fn cap_file(path: &Path) -> Result<u64> {
    let size =
        fs::metadata(path).map_err(|_| Error::FeedbackLogUnavailable { reason: LOG_IO })?.len();
    if size <= MAX_LOG_FILE_BYTES {
        return Ok(size);
    }
    let bytes = fs::read(path).map_err(|_| Error::FeedbackLogUnavailable { reason: LOG_IO })?;
    let limit = MAX_LOG_FILE_BYTES as usize;
    let tail_start = bytes.len() - limit;
    let starts_on_line_boundary = tail_start == 0 || bytes[tail_start - 1] == b'\n';
    let start = if starts_on_line_boundary {
        tail_start
    } else {
        bytes[tail_start..]
            .iter()
            .position(|byte| *byte == b'\n')
            .map_or(bytes.len(), |offset| tail_start + offset + 1)
    };
    fs::write(path, &bytes[start..])
        .map_err(|_| Error::FeedbackLogUnavailable { reason: LOG_IO })?;
    fs::metadata(path)
        .map(|metadata| metadata.len())
        .map_err(|_| Error::FeedbackLogUnavailable { reason: LOG_IO })
}

struct LogFile {
    current: PathBuf,
    rolled: PathBuf,
    file: File,
    size: u64,
}

impl LogFile {
    fn open(directory: &Path) -> Result<Self> {
        DirBuilder::new()
            .recursive(true)
            .mode(store::PRIVATE_DIRECTORY_MODE)
            .create(directory)
            .map_err(|_| Error::FeedbackLogUnavailable { reason: LOG_IO })?;
        let current = directory.join(LOG_FILE);
        let rolled = directory.join(ROLLED_FILE);
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&current)
            .map_err(|_| Error::FeedbackLogUnavailable { reason: LOG_IO })?;
        let size = cap_file(&current)?;
        if rolled.exists() {
            cap_file(&rolled)?;
        }
        Ok(Self { current, rolled, file, size })
    }

    fn append(&mut self, bytes: &[u8]) -> io::Result<()> {
        let bytes = if bytes.len() as u64 > MAX_LOG_FILE_BYTES {
            &bytes[bytes.len() - MAX_LOG_FILE_BYTES as usize..]
        } else {
            bytes
        };
        if self.size + bytes.len() as u64 > MAX_LOG_FILE_BYTES {
            if self.rolled.exists() {
                fs::remove_file(&self.rolled)?;
            }
            fs::rename(&self.current, &self.rolled)?;
            self.file = OpenOptions::new().create(true).append(true).open(&self.current)?;
            self.size = 0;
        }
        self.file.write_all(bytes)?;
        self.size += bytes.len() as u64;
        Ok(())
    }
}

struct LogVisitor(String);

impl Visit for LogVisitor {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        use std::fmt::Write;
        let _ = write!(self.0, " {}={value:?}", field.name());
    }
}

pub struct RollingSubscriber {
    file: Mutex<Option<LogFile>>,
    directory: Option<PathBuf>,
    next_id: AtomicU64,
}

impl RollingSubscriber {
    pub fn open(directory: &Path) -> Result<Self> {
        Ok(Self {
            file: Mutex::new(Some(LogFile::open(directory)?)),
            directory: Some(directory.to_path_buf()),
            next_id: AtomicU64::new(1),
        })
    }

    pub fn deferred(directory: &Path) -> Self {
        Self {
            file: Mutex::new(None),
            directory: Some(directory.to_path_buf()),
            next_id: AtomicU64::new(1),
        }
    }

    fn app_data() -> Self {
        Self { file: Mutex::new(None), directory: None, next_id: AtomicU64::new(1) }
    }

    fn append(&self, bytes: &[u8]) -> Result<()> {
        let mut file =
            self.file.lock().map_err(|_| Error::FeedbackLogUnavailable { reason: LOG_IO })?;
        if file.is_none() {
            let directory = match &self.directory {
                Some(directory) => directory.clone(),
                None => workspace_runtime::app_data::app_data_dir()?,
            };
            *file = Some(LogFile::open(&directory)?);
        }
        file.as_mut()
            .ok_or(Error::FeedbackLogUnavailable { reason: LOG_IO })?
            .append(bytes)
            .map_err(|_| Error::FeedbackLogUnavailable { reason: LOG_IO })
    }
}

impl Subscriber for RollingSubscriber {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        *metadata.level() <= tracing::Level::INFO
    }

    fn new_span(&self, _attributes: &Attributes<'_>) -> Id {
        Id::from_u64(self.next_id.fetch_add(1, Ordering::Relaxed))
    }

    fn record(&self, _span: &Id, _values: &Record<'_>) {}

    fn record_follows_from(&self, _span: &Id, _follows: &Id) {}

    fn event(&self, event: &Event<'_>) {
        let mut visitor = LogVisitor(String::new());
        event.record(&mut visitor);
        let line =
            format!("{} {}{}\n", event.metadata().level(), event.metadata().target(), visitor.0);
        if let Err(error) = self.append(line.as_bytes()) {
            eprintln!("app log write failed: {error}");
        }
    }

    fn enter(&self, _span: &Id) {}

    fn exit(&self, _span: &Id) {}
}

pub fn initialize() -> Result<()> {
    let directory = workspace_runtime::app_data::app_data_dir()?;
    let subscriber = RollingSubscriber::open(&directory)?;
    tracing::subscriber::set_global_default(subscriber)
        .map_err(|_| Error::FeedbackLogUnavailable { reason: LOG_INIT })
}

pub fn initialize_deferred() -> Result<()> {
    tracing::subscriber::set_global_default(RollingSubscriber::app_data())
        .map_err(|_| Error::FeedbackLogUnavailable { reason: LOG_INIT })
}

pub fn prepare_preview() -> Result<()> {
    let directory = workspace_runtime::app_data::app_data_dir()?;
    LogFile::open(&directory)?;
    Ok(())
}

pub fn preview() -> Result<FeedbackLogPreview> {
    let directory = workspace_runtime::app_data::app_data_dir()?;
    let path = directory.join(LOG_FILE);
    let size =
        fs::metadata(&path).map_err(|_| Error::FeedbackLogUnavailable { reason: LOG_IO })?.len();
    if size > MAX_LOG_FILE_BYTES {
        return Err(Error::FeedbackLogUnavailable { reason: LOG_IO });
    }
    let bytes = fs::read(path).map_err(|_| Error::FeedbackLogUnavailable { reason: LOG_IO })?;
    let redacted = providers::feedback::redact_log(&String::from_utf8_lossy(&bytes))?;
    let start = redacted.len().saturating_sub(MAX_PREVIEW_BYTES);
    let start = match redacted.char_indices().find(|(index, _)| *index >= start) {
        Some((index, _)) => index,
        None => redacted.len(),
    };
    let text = redacted[start..].to_owned();
    let attachment = providers::feedback::log_attachment(&text)?;
    Ok(FeedbackLogPreview { text, attachment })
}
