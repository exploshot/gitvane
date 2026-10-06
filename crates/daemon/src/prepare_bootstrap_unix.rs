use std::fs::{File, Metadata};
use std::io::{Read, Write};
use std::os::fd::AsFd;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::fs::{
    AtFlags, FlockOperation, Mode, OFlags, RenameFlags, fcntl_getfl, fcntl_setfl, flock, mkdirat,
    open, openat, renameat_with, statat, unlinkat,
};
use sha2::{Digest, Sha256};
use shared_errors::DaemonBootstrapError as Error;
use shared_types::daemon_artifact::{
    DAEMON_ARTIFACT_FILENAME, DaemonArtifactManifest, DaemonArtifactTarget,
};
use shared_types::daemon_bootstrap::{
    BootstrapInstallDisposition, BootstrapToken, DaemonBootstrapReceipt, DaemonBootstrapRequest,
    MAX_BOOTSTRAP_FRAME_BYTES, decode_bootstrap_frame, encode_bootstrap_receipt,
};
use tokio::signal::unix::{SignalKind, signal};

const PRIVATE_DIRECTORY: u32 = 0o700;
const PRIVATE_FILE: u32 = 0o600;
const EXECUTABLE_MODE: u32 = 0o700;
const MODE_MASK: u32 = 0o7777;
const FILE_TYPE_MASK: u32 = 0o170000;
const DIRECTORY_TYPE: u32 = 0o040000;
const UNTRUSTED_WRITE: u32 = 0o022;
const STICKY_BIT: u32 = 0o1000;
const ROOT_UID: u32 = 0;
const IO_DEADLINE: Duration = Duration::from_secs(5);
const FRAME_TOTAL_DEADLINE: Duration = Duration::from_secs(60);
const POLL_INTERVAL: Duration = Duration::from_millis(50);
const IO_CHUNK: usize = 4096;
const CANDIDATE_NONCE_BYTES: usize = 16;
const INSTALL_ROOT: &str = ".gitvane";
const BIN_DIRECTORY: &str = "bin";
const INSTALL_LOCK: &str = ".bootstrap.lock";
const CONFIG_FILE: &str = "config.json";
const TOKEN_FILE: &str = "token";
#[cfg(target_os = "linux")]
const SELF_EXECUTABLE: &str = "/proc/self/exe";

type Result<T> = std::result::Result<T, Error>;

fn private_mode(mode: u32) -> Result<Mode> {
    match mode {
        PRIVATE_DIRECTORY => Ok(Mode::RWXU),
        PRIVATE_FILE => Ok(Mode::RUSR | Mode::WUSR),
        _ => Err(Error::UnsafeResource),
    }
}

#[tokio::main]
pub async fn run() -> Result<()> {
    let target = compiled_target()?;
    let mut terminate = signal(SignalKind::terminate()).map_err(|error| io("signal", error))?;
    let mut interrupt = signal(SignalKind::interrupt()).map_err(|error| io("signal", error))?;
    let mut hangup = signal(SignalKind::hangup()).map_err(|error| io("signal", error))?;
    let cancelled = Arc::new(AtomicBool::new(false));
    let worker_cancelled = Arc::clone(&cancelled);
    let mut worker = tokio::task::spawn_blocking(move || execute(target, &worker_cancelled));
    tokio::select! {
        result = &mut worker => result.map_err(|_| io_kind("worker", std::io::ErrorKind::Other))?,
        _ = terminate.recv() => {
            cancelled.store(true, Ordering::Release);
            worker.await.map_err(|_| io_kind("worker", std::io::ErrorKind::Other))?
        }
        _ = interrupt.recv() => {
            cancelled.store(true, Ordering::Release);
            worker.await.map_err(|_| io_kind("worker", std::io::ErrorKind::Other))?
        }
        _ = hangup.recv() => {
            cancelled.store(true, Ordering::Release);
            worker.await.map_err(|_| io_kind("worker", std::io::ErrorKind::Other))?
        }
    }
}

fn compiled_target() -> Result<DaemonArtifactTarget> {
    #[cfg(all(target_os = "linux", target_env = "musl", target_arch = "aarch64"))]
    {
        Ok(DaemonArtifactTarget::Aarch64UnknownLinuxMusl)
    }
    #[cfg(all(target_os = "linux", target_env = "musl", target_arch = "x86_64"))]
    {
        Ok(DaemonArtifactTarget::X86_64UnknownLinuxMusl)
    }
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        Ok(DaemonArtifactTarget::Aarch64AppleDarwin)
    }
    #[cfg(not(any(
        all(target_os = "linux", target_env = "musl", target_arch = "aarch64"),
        all(target_os = "linux", target_env = "musl", target_arch = "x86_64"),
        all(target_os = "macos", target_arch = "aarch64"),
    )))]
    {
        Err(Error::ExecutableMismatch)
    }
}

#[cfg(target_os = "linux")]
fn open_self_image() -> Result<File> {
    Ok(File::from(
        open(SELF_EXECUTABLE, OFlags::RDONLY | OFlags::CLOEXEC, Mode::empty())
            .map_err(|error| io("open_self", error.into()))?,
    ))
}

#[cfg(target_os = "macos")]
fn open_self_image() -> Result<File> {
    let path = std::env::current_exe().map_err(|error| io("current_exe", error))?;
    Ok(File::from(
        open(path.as_path(), OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC, Mode::empty())
            .map_err(|error| io("open_self", error.into()))?,
    ))
}

fn execute(target: DaemonArtifactTarget, cancelled: &AtomicBool) -> Result<()> {
    let frame = read_frame(cancelled)?;
    let (request, token) = decode_bootstrap_frame(&frame, env!("CARGO_PKG_VERSION"))?.into_parts();
    if request.artifact().target() != target {
        return Err(Error::ExecutableMismatch);
    }
    let source = open_self_image()?;
    let image = verified_image(source, request.artifact())?;
    rustix::process::umask(Mode::RWXG | Mode::RWXO);
    prepare(&request, &token, &image, cancelled, |receipt| write_receipt(receipt, cancelled))
}

fn prepare(
    request: &DaemonBootstrapRequest,
    token: &BootstrapToken,
    image: &[u8],
    cancelled: &AtomicBool,
    emit: impl FnOnce(&[u8]) -> Result<()>,
) -> Result<()> {
    checkpoint(cancelled)?;
    verify_bytes(image, request.artifact())?;
    let home = base_directory(Path::new(request.managed_home()), false)?;
    let runtime_base = base_directory(Path::new(request.runtime_base()), true)?;
    let runtime_name = format!("gv-{}", request.session_id());
    absent(&runtime_base, &runtime_name)?;
    let managed = ensure_directory(&home, INSTALL_ROOT)?;
    let _lock = install_lock(&managed)?;
    verify_base(Path::new(request.managed_home()), &home, false)?;
    verify_child(&home, INSTALL_ROOT, &managed, PRIVATE_DIRECTORY, true)?;
    let bin = ensure_directory(&managed, BIN_DIRECTORY)?;
    let disposition = install(&bin, request.artifact(), image, cancelled)?;
    verify_child(&managed, BIN_DIRECTORY, &bin, PRIVATE_DIRECTORY, true)?;
    verify_base(Path::new(request.runtime_base()), &runtime_base, true)?;
    let mut journal = Journal::default();
    let result = (|| {
        checkpoint(cancelled)?;
        let runtime = journal.directory(&runtime_base, &runtime_name)?;
        journal.file(&runtime, CONFIG_FILE, request.runtime_config_json(), PRIVATE_FILE)?;
        checkpoint(cancelled)?;
        journal.file(&runtime, TOKEN_FILE, token.as_bytes(), PRIVATE_FILE)?;
        sync(&runtime)?;
        sync(&runtime_base)?;
        let config = crate::config::load(Path::new(&request.runtime_directory()))
            .map_err(|_| Error::UnsafeResource)?;
        crate::config::verify_directory(&config).map_err(|_| Error::UnsafeResource)?;
        if identity(&config.directory)? != identity(&runtime)? || config.token != *token.as_bytes()
        {
            return Err(Error::UnsafeResource);
        }
        if config.repositories.len() != request.repositories().len()
            || config.repositories.iter().zip(request.repositories()).any(|(actual, expected)| {
                actual.label != expected.label().as_str()
                    || actual.path != Path::new(expected.path())
            })
        {
            return Err(Error::InvalidRepositories);
        }
        verify_base(Path::new(request.managed_home()), &home, false)?;
        verify_child(&home, INSTALL_ROOT, &managed, PRIVATE_DIRECTORY, true)?;
        verify_child(&managed, BIN_DIRECTORY, &bin, PRIVATE_DIRECTORY, true)?;
        let installed = open_private_directory(&bin, request.artifact().sha256())?;
        verified_image(
            open_private_file(&installed, DAEMON_ARTIFACT_FILENAME, EXECUTABLE_MODE)?,
            request.artifact(),
        )?;
        checkpoint(cancelled)?;
        let receipt =
            encode_bootstrap_receipt(&DaemonBootstrapReceipt::prepared(request, disposition))?;
        emit(&receipt)
    })();
    match result {
        Ok(()) => {
            journal.entries.clear();
            Ok(())
        }
        Err(primary) => Err(journal.failure(primary)),
    }
}

fn install(
    bin: &File,
    manifest: &DaemonArtifactManifest,
    image: &[u8],
    cancelled: &AtomicBool,
) -> Result<BootstrapInstallDisposition> {
    match statat(bin, manifest.sha256(), AtFlags::SYMLINK_NOFOLLOW) {
        Ok(_) => {
            verify_installed(bin, manifest)?;
            return Ok(BootstrapInstallDisposition::Reused);
        }
        Err(error) if error == rustix::io::Errno::NOENT => {}
        Err(error) => return Err(io("inspect_install", error.into())),
    }
    checkpoint(cancelled)?;
    let mut random = [0; CANDIDATE_NONCE_BYTES];
    getrandom::fill(&mut random)
        .map_err(|_| io_kind("candidate_random", std::io::ErrorKind::Other))?;
    let nonce = random.iter().map(|byte| format!("{byte:02x}")).collect::<String>();
    let name = format!(".candidate-{nonce}");
    let mut journal = Journal::default();
    let result = (|| {
        let candidate = journal.directory(bin, &name)?;
        journal.file(&candidate, DAEMON_ARTIFACT_FILENAME, image, EXECUTABLE_MODE)?;
        sync(&candidate)?;
        checkpoint(cancelled)?;
        match renameat_with(bin, &name, bin, manifest.sha256(), RenameFlags::NOREPLACE) {
            Ok(()) => {
                journal.entries.clear();
                sync(bin)?;
                Ok(BootstrapInstallDisposition::Installed)
            }
            Err(error) if error == rustix::io::Errno::EXIST => {
                verify_installed(bin, manifest)?;
                journal.rollback()?;
                Ok(BootstrapInstallDisposition::Reused)
            }
            Err(error) => Err(io("publish_artifact", error.into())),
        }
    })();
    result.map_err(|primary| journal.failure(primary))
}

fn verify_installed(bin: &File, manifest: &DaemonArtifactManifest) -> Result<()> {
    let directory = open_private_directory(bin, manifest.sha256())?;
    verified_image(
        open_private_file(&directory, DAEMON_ARTIFACT_FILENAME, EXECUTABLE_MODE)?,
        manifest,
    )?;
    Ok(())
}

fn verified_image(mut file: File, manifest: &DaemonArtifactManifest) -> Result<Vec<u8>> {
    private_metadata(&file, EXECUTABLE_MODE, false)?;
    if file.metadata().map_err(|error| io("image_metadata", error))?.len() != manifest.byte_length()
    {
        return Err(Error::ExecutableMismatch);
    }
    let mut bytes = Vec::new();
    (&mut file)
        .take(manifest.byte_length() + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| io("read_image", error))?;
    verify_bytes(&bytes, manifest)?;
    Ok(bytes)
}

fn verify_bytes(bytes: &[u8], manifest: &DaemonArtifactManifest) -> Result<()> {
    if bytes.len() as u64 != manifest.byte_length()
        || format!("{:x}", Sha256::digest(bytes)) != manifest.sha256()
    {
        return Err(Error::ExecutableMismatch);
    }
    Ok(())
}

fn base_directory(path: &Path, private: bool) -> Result<File> {
    if !path.is_absolute() {
        return Err(Error::InvalidPath);
    }
    let mut directory = File::from(
        open("/", directory_flags(), Mode::empty())
            .map_err(|error| io("open_root", error.into()))?,
    );
    let mut require_private_child = false;
    for part in path.components() {
        match part {
            Component::RootDir => {
                safe_ancestor(&directory, false)?;
            }
            Component::Normal(name) => {
                directory = File::from(
                    openat(&directory, name, directory_flags(), Mode::empty())
                        .map_err(|error| io("open_base", error.into()))?,
                );
                require_private_child = safe_ancestor(&directory, require_private_child)?;
            }
            _ => return Err(Error::InvalidPath),
        }
    }
    let metadata = directory.metadata().map_err(|error| io("base_metadata", error))?;
    if require_private_child
        || metadata.uid() != uid()
        || metadata.mode() & UNTRUSTED_WRITE != 0
        || (private && metadata.mode() & MODE_MASK != PRIVATE_DIRECTORY)
    {
        return Err(Error::UnsafeResource);
    }
    Ok(directory)
}

fn safe_ancestor(directory: &File, private_child: bool) -> Result<bool> {
    let metadata = directory.metadata().map_err(|error| io("ancestor_metadata", error))?;
    if !metadata.is_dir() || (metadata.uid() != ROOT_UID && metadata.uid() != uid()) {
        return Err(Error::UnsafeResource);
    }
    if private_child
        && (metadata.uid() != uid() || metadata.mode() & MODE_MASK != PRIVATE_DIRECTORY)
    {
        return Err(Error::UnsafeResource);
    }
    if metadata.mode() & UNTRUSTED_WRITE == 0 {
        return Ok(false);
    }
    if metadata.uid() == ROOT_UID && metadata.mode() & STICKY_BIT != 0 {
        return Ok(true);
    }
    Err(Error::UnsafeResource)
}

fn ensure_directory(parent: &File, name: &str) -> Result<File> {
    match mkdirat(parent, name, private_mode(PRIVATE_DIRECTORY)?) {
        Ok(()) => {
            sync(parent)?;
        }
        Err(error) if error == rustix::io::Errno::EXIST => {}
        Err(error) => return Err(io("create_managed_directory", error.into())),
    }
    open_private_directory(parent, name)
}

fn install_lock(parent: &File) -> Result<File> {
    let flags = OFlags::RDWR | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK;
    let fd = match openat(
        parent,
        INSTALL_LOCK,
        flags | OFlags::CREATE | OFlags::EXCL,
        private_mode(PRIVATE_FILE)?,
    ) {
        Ok(fd) => {
            sync(parent)?;
            fd
        }
        Err(error) if error == rustix::io::Errno::EXIST => {
            openat(parent, INSTALL_LOCK, flags, Mode::empty())
                .map_err(|error| io("open_lock", error.into()))?
        }
        Err(error) => return Err(io("create_lock", error.into())),
    };
    let file = File::from(fd);
    private_metadata(&file, PRIVATE_FILE, false)?;
    match flock(&file, FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => {}
        Err(error) if error == rustix::io::Errno::WOULDBLOCK => return Err(Error::Conflict),
        Err(error) => return Err(io("lock", error.into())),
    }
    verify_child(parent, INSTALL_LOCK, &file, PRIVATE_FILE, false)?;
    Ok(file)
}

fn directory_flags() -> OFlags {
    OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC
}
fn uid() -> u32 {
    rustix::process::geteuid().as_raw()
}
fn identity(file: &File) -> Result<(u64, u64)> {
    let metadata = file.metadata().map_err(|error| io("identity", error))?;
    Ok((metadata.dev(), metadata.ino()))
}
fn private_metadata(file: &File, mode: u32, directory: bool) -> Result<Metadata> {
    let metadata = file.metadata().map_err(|error| io("private_metadata", error))?;
    if metadata.uid() != uid()
        || metadata.mode() & MODE_MASK != mode
        || (directory && !metadata.is_dir())
        || (!directory && (!metadata.is_file() || metadata.nlink() != 1))
    {
        return Err(Error::UnsafeResource);
    }
    Ok(metadata)
}
fn open_private_directory(parent: &File, name: &str) -> Result<File> {
    let file = File::from(
        openat(parent, name, directory_flags(), Mode::empty())
            .map_err(|error| io("open_private_directory", error.into()))?,
    );
    private_metadata(&file, PRIVATE_DIRECTORY, true)?;
    Ok(file)
}
fn open_private_file(parent: &File, name: &str, mode: u32) -> Result<File> {
    let file = File::from(
        openat(
            parent,
            name,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
            Mode::empty(),
        )
        .map_err(|error| io("open_private_file", error.into()))?,
    );
    private_metadata(&file, mode, false)?;
    Ok(file)
}
fn verify_child(
    parent: &File,
    name: &str,
    expected: &File,
    mode: u32,
    directory: bool,
) -> Result<()> {
    let current = if directory {
        open_private_directory(parent, name)?
    } else {
        open_private_file(parent, name, mode)?
    };
    if identity(&current)? != identity(expected)? {
        return Err(Error::UnsafeResource);
    }
    Ok(())
}
fn verify_base(path: &Path, expected: &File, private: bool) -> Result<()> {
    if identity(&base_directory(path, private)?)? != identity(expected)? {
        return Err(Error::UnsafeResource);
    }
    Ok(())
}
fn absent(parent: &File, name: &str) -> Result<()> {
    match statat(parent, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(_) => Err(Error::Conflict),
        Err(error) if error == rustix::io::Errno::NOENT => Ok(()),
        Err(error) => Err(io("inspect_destination", error.into())),
    }
}
fn sync(file: &File) -> Result<()> {
    file.sync_all().map_err(|error| io("sync", error))
}

struct OwnedEntry {
    parent: File,
    name: String,
    identity: (u64, u64),
    directory: bool,
    mode: u32,
}
#[derive(Default)]
struct Journal {
    entries: Vec<OwnedEntry>,
}
impl Journal {
    fn directory(&mut self, parent: &File, name: &str) -> Result<File> {
        self.directory_with(parent, name, open_private_directory)
    }
    fn directory_with(
        &mut self,
        parent: &File,
        name: &str,
        open: impl FnOnce(&File, &str) -> Result<File>,
    ) -> Result<File> {
        let retained_parent = parent.try_clone().map_err(|error| io("retain_parent", error))?;
        match mkdirat(parent, name, private_mode(PRIVATE_DIRECTORY)?) {
            Ok(()) => {}
            Err(error) if error == rustix::io::Errno::EXIST => return Err(Error::Conflict),
            Err(error) => return Err(io("create_attempt_directory", error.into())),
        }
        let entry = statat(parent, name, AtFlags::SYMLINK_NOFOLLOW)
            .map_err(|error| untracked(io("identify_attempt_directory", error.into())))?;
        let inode = (entry.st_dev as u64, entry.st_ino as u64);
        self.entries.push(OwnedEntry {
            parent: retained_parent,
            name: name.to_owned(),
            identity: inode,
            directory: true,
            mode: PRIVATE_DIRECTORY,
        });
        let file = open(parent, name)?;
        if identity(&file)? != inode {
            return Err(Error::UnsafeResource);
        }
        Ok(file)
    }
    fn file(&mut self, parent: &File, name: &str, bytes: &[u8], mode: u32) -> Result<()> {
        let retained_parent = parent.try_clone().map_err(|error| io("retain_parent", error))?;
        let mut file = File::from(
            openat(
                parent,
                name,
                OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                private_mode(mode)?,
            )
            .map_err(|error| io("create_attempt_file", error.into()))?,
        );
        let inode = identity(&file).map_err(untracked)?;
        self.entries.push(OwnedEntry {
            parent: retained_parent,
            name: name.to_owned(),
            identity: inode,
            directory: false,
            mode,
        });
        private_metadata(&file, mode, false)?;
        file.write_all(bytes).map_err(|error| io("write_attempt_file", error))?;
        sync(&file)
    }
    fn rollback(&mut self) -> Result<()> {
        while let Some(entry) = self.entries.last() {
            if entry.directory {
                let current = statat(&entry.parent, &entry.name, AtFlags::SYMLINK_NOFOLLOW)
                    .map_err(|error| io("rollback_stat", error.into()))?;
                if (current.st_dev as u64, current.st_ino as u64) != entry.identity
                    || current.st_uid != uid()
                    || current.st_mode as u32 & FILE_TYPE_MASK != DIRECTORY_TYPE
                    || current.st_mode as u32 & MODE_MASK != entry.mode
                {
                    return Err(Error::UnsafeResource);
                }
            } else {
                let file = open_private_file(&entry.parent, &entry.name, entry.mode)?;
                if identity(&file)? != entry.identity {
                    return Err(Error::UnsafeResource);
                }
            }
            unlinkat(
                &entry.parent,
                &entry.name,
                if entry.directory { AtFlags::REMOVEDIR } else { AtFlags::empty() },
            )
            .map_err(|error| io("rollback_unlink", error.into()))?;
            sync(&entry.parent)?;
            self.entries.pop();
        }
        Ok(())
    }
    fn failure(&mut self, primary: Error) -> Error {
        match self.rollback() {
            Ok(()) => primary,
            Err(cleanup) => {
                Error::CleanupFailed { primary: Box::new(primary), cleanup: Box::new(cleanup) }
            }
        }
    }
}
fn untracked(primary: Error) -> Error {
    Error::CleanupFailed { primary: Box::new(primary), cleanup: Box::new(Error::UnsafeResource) }
}

fn checkpoint(cancelled: &AtomicBool) -> Result<()> {
    if cancelled.load(Ordering::Acquire) {
        return Err(io_kind("cancelled", std::io::ErrorKind::Interrupted));
    }
    Ok(())
}
fn wait_ready(
    fd: &impl AsFd,
    events: PollFlags,
    deadline: Instant,
    cancelled: &AtomicBool,
) -> Result<()> {
    loop {
        checkpoint(cancelled)?;
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .ok_or_else(|| io_kind("stream_deadline", std::io::ErrorKind::TimedOut))?;
        let timeout = Timespec::try_from(remaining.min(POLL_INTERVAL))
            .map_err(|_| io_kind("stream_deadline", std::io::ErrorKind::InvalidInput))?;
        let mut descriptors = [PollFd::new(fd, events)];
        match poll(&mut descriptors, Some(&timeout)) {
            Ok(0) => {}
            Ok(_) => return Ok(()),
            Err(error) if error == rustix::io::Errno::INTR => {}
            Err(error) => return Err(io("stream_poll", error.into())),
        }
    }
}
fn nonblocking(fd: &impl AsFd) -> Result<()> {
    let flags = fcntl_getfl(fd).map_err(|error| io("stream_flags", error.into()))?;
    fcntl_setfl(fd, flags | OFlags::NONBLOCK)
        .map_err(|error| io("stream_nonblocking", error.into()))
}
fn read_frame(cancelled: &AtomicBool) -> Result<Vec<u8>> {
    let input = std::io::stdin();
    read_frame_from(&input, cancelled, IO_DEADLINE, FRAME_TOTAL_DEADLINE)
}
fn read_frame_from(
    input: &impl AsFd,
    cancelled: &AtomicBool,
    idle_limit: Duration,
    overall_limit: Duration,
) -> Result<Vec<u8>> {
    nonblocking(input)?;
    let started = Instant::now();
    let overall_deadline = started + overall_limit;
    let mut idle_deadline = started + idle_limit;
    let mut bytes = Vec::new();
    let mut buffer = [0; IO_CHUNK];
    loop {
        wait_ready(input, PollFlags::IN, idle_deadline.min(overall_deadline), cancelled)?;
        let remaining = (MAX_BOOTSTRAP_FRAME_BYTES + 1 - bytes.len()).min(buffer.len());
        match rustix::io::read(input, &mut buffer[..remaining]) {
            Ok(0) => return Ok(bytes),
            Ok(count) => {
                bytes.extend_from_slice(&buffer[..count]);
                if bytes.len() > MAX_BOOTSTRAP_FRAME_BYTES {
                    return Err(Error::InputTooLarge);
                }
                idle_deadline = Instant::now() + idle_limit;
            }
            Err(error) if error == rustix::io::Errno::AGAIN || error == rustix::io::Errno::INTR => {
            }
            Err(error) => return Err(io("read_frame", error.into())),
        }
    }
}
fn write_receipt(bytes: &[u8], cancelled: &AtomicBool) -> Result<()> {
    let output = std::io::stdout();
    nonblocking(&output)?;
    let deadline = Instant::now() + IO_DEADLINE;
    let mut remaining = bytes;
    while !remaining.is_empty() {
        wait_ready(&output, PollFlags::OUT, deadline, cancelled)?;
        match rustix::io::write(&output, remaining) {
            Ok(0) => return Err(io_kind("write_receipt", std::io::ErrorKind::WriteZero)),
            Ok(count) => {
                remaining = &remaining[count..];
            }
            Err(error) if error == rustix::io::Errno::AGAIN || error == rustix::io::Errno::INTR => {
            }
            Err(error) => return Err(io("write_receipt", error.into())),
        }
    }
    Ok(())
}
fn io(operation: &'static str, source: std::io::Error) -> Error {
    Error::Io { operation, source }
}
fn io_kind(operation: &'static str, kind: std::io::ErrorKind) -> Error {
    io(operation, kind.into())
}
