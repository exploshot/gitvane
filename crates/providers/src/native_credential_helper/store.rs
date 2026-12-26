use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use rustix::io::Errno;
use tempfile::NamedTempFile;
use zeroize::Zeroizing;

use super::Options;
use super::credential::{Credential, Secret};
use crate::git_config_credentials::{APPROVE_ACTION, FILL_ACTION, REJECT_ACTION};

pub(super) const OPTIONS: &[&str] = &["file"];
const HOME: &str = "HOME";
pub(super) const LOCK_WAIT: Duration = Duration::from_secs(1);
const LOCK_POLL_INTERVAL: Duration = Duration::from_millis(10);
const HOME_FILE: &str = ".git-credentials";
const CONFIG_HOME: &str = "XDG_CONFIG_HOME";
const CONFIG_BENEATH_HOME: &str = ".config";
const CONFIG_FILE: &str = "git/credentials";
const LOCK_SUFFIX: &str = ".lock";
const MAX_LINKS: usize = 40;

pub(super) struct Patience<'a> {
    limit: Duration,
    started: Instant,
    cancelled: &'a AtomicBool,
}

impl<'a> Patience<'a> {
    pub(super) fn new(
        timeout: Option<Duration>,
        longest: Duration,
        cancelled: &'a AtomicBool,
    ) -> Self {
        let limit = timeout.map_or(longest, |timeout| timeout.min(longest));
        Self { limit, started: Instant::now(), cancelled }
    }

    pub(super) fn limit(&self) -> Duration {
        self.limit
    }

    pub(super) fn check(&self) -> io::Result<()> {
        if self.cancelled.load(Ordering::Acquire) {
            return Err(ErrorKind::ConnectionAborted.into());
        }
        if self.started.elapsed() >= self.limit {
            return Err(ErrorKind::TimedOut.into());
        }
        Ok(())
    }
}

pub(super) fn run(
    mut options: Options,
    repository: &Path,
    action: &str,
    credential: &Credential,
    patience: &Patience<'_>,
) -> io::Result<Vec<u8>> {
    let files: Vec<PathBuf> = match options.pop() {
        Some((_, file)) => vec![repository.join(file)],
        None => default_files().map(|file| repository.join(file)).collect(),
    };
    match action {
        FILL_ACTION => return find(&files, credential),
        APPROVE_ACTION => save(&files, credential, patience)?,
        REJECT_ACTION => {
            for file in files.iter().filter(|file| file.exists()) {
                rewrite(file, b"", |held| held.is_refused_by(credential), patience)?;
            }
        }
        _ => return Err(ErrorKind::InvalidInput.into()),
    }
    Ok(Vec::new())
}

fn default_files() -> impl Iterator<Item = PathBuf> {
    let directory = |variable: &str| {
        std::env::var_os(variable).filter(|value| !value.is_empty()).map(PathBuf::from)
    };
    let home = directory(HOME);
    let config =
        directory(CONFIG_HOME).or_else(|| home.as_ref().map(|home| home.join(CONFIG_BENEATH_HOME)));
    [home.map(|home| home.join(HOME_FILE)), config.map(|config| config.join(CONFIG_FILE))]
        .into_iter()
        .flatten()
}

fn find(files: &[PathBuf], wanted: &Credential) -> io::Result<Vec<u8>> {
    for file in files {
        let contents: Secret = match std::fs::read(file) {
            Ok(contents) => contents.into(),
            Err(error)
                if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::PermissionDenied) =>
            {
                continue;
            }
            Err(error) => return Err(error),
        };
        let found = contents
            .split(|byte| *byte == b'\n')
            .filter_map(Credential::from_line)
            .find(|held| held.serves(wanted));
        if let Some(found) = found {
            return Ok(found.answer());
        }
    }
    Ok(Vec::new())
}

fn save(files: &[PathBuf], credential: &Credential, patience: &Patience<'_>) -> io::Result<()> {
    let Some(line) = credential.to_line() else { return Ok(()) };
    let file =
        files.iter().find(|file| file.exists()).or(files.first()).ok_or(ErrorKind::NotFound)?;
    rewrite(file, &line, |held| held.serves(credential), patience)
}

fn rewrite(
    file: &Path,
    added: &[u8],
    removed: impl Fn(&Credential) -> bool,
    patience: &Patience<'_>,
) -> io::Result<()> {
    let target = link_target(file)?;
    let mut lock = lock(&target, patience)?;
    let contents: Secret = match std::fs::read(&target) {
        Ok(contents) => contents.into(),
        Err(error) if error.kind() == ErrorKind::NotFound => Secret::default(),
        Err(error) => return Err(error),
    };
    let mut rewritten =
        Zeroizing::new(Vec::with_capacity(added.len() + contents.len() + b"\n".len()));
    rewritten.extend_from_slice(added);
    let mut lines = contents.split(|byte| *byte == b'\n').peekable();
    while let Some(line) = lines.next() {
        let ends_file = lines.peek().is_none() && line.is_empty();
        if !ends_file && !Credential::from_line(line).is_some_and(|held| removed(&held)) {
            rewritten.extend_from_slice(line);
            rewritten.push(b'\n');
        }
    }
    lock.write_all(&rewritten)?;
    lock.as_file().sync_all()?;
    lock.persist(&target).map_err(|failure| failure.error)?;
    Ok(())
}

fn lock(target: &Path, patience: &Patience<'_>) -> io::Result<NamedTempFile> {
    let (Some(directory), Some(name)) = (target.parent(), target.file_name()) else {
        return Err(ErrorKind::InvalidInput.into());
    };
    loop {
        let created = tempfile::Builder::new()
            .prefix(name)
            .suffix(LOCK_SUFFIX)
            .rand_bytes(0)
            .tempfile_in(directory);
        match created {
            Err(error) if error.kind() == ErrorKind::AlreadyExists => patience.check()?,
            outcome => return outcome,
        }
        std::thread::sleep(LOCK_POLL_INTERVAL);
    }
}

fn link_target(file: &Path) -> io::Result<PathBuf> {
    let mut target = file.to_path_buf();
    for _ in 0..MAX_LINKS {
        match std::fs::read_link(&target) {
            Ok(next) => {
                target.pop();
                target.push(next);
            }
            Err(error) if matches!(error.kind(), ErrorKind::InvalidInput | ErrorKind::NotFound) => {
                return Ok(target);
            }
            Err(error) => return Err(error),
        }
    }
    Err(Errno::LOOP.into())
}
