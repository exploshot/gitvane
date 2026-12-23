use crate::RepositoryLeaseFence;
use crate::host_bundle_reader::{HOST_BUNDLE_READER_ARGUMENT, serve_conflict_bundle};
use crate::microvm::protocol::HOST_NONCE_BYTES;
use crate::microvm::session::McpHostChannel;
use crate::run_value_redaction::RunValueRedactor;
use shared_errors::{Error, MicroVmRefusal, MicroVmSessionId, MicroVmStage, Result};
use shared_types::agent_runtime::AgentRunId;
use std::ffi::OsString;
use std::io::{Read as _, Write as _};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::UnixStream as StdUnixStream;
use std::path::PathBuf;
use std::time::Duration;

const HOST_RELAY_SOCKET_ENV: &str = "GITVANE_HOST_RELAY_SOCKET";
pub(crate) const HOST_RELAY_ARGUMENT: &str = "--gitvane-host-relay";
const HOST_RELAY_HELLO_NAME: &str = "h";
const HOST_RELAY_FAILURE: &str = "host relay connection or I/O failed";
const HOST_RELAY_SOCKET_NAME: &str = "r";
const HOST_RELAY_DIRECTORY_MODE: u32 = 0o700;
const HOST_RELAY_SOCKET_MODE: u32 = 0o600;
const HOST_RELAY_SOCKET_MAX_BYTES: usize = 103;
const HOST_RELAY_HELLO_MAX_BYTES: usize = 1024;
const HOST_RELAY_ACCEPT_TIMEOUT: Duration = Duration::from_secs(20);

pub(crate) fn relay_refused() -> Error {
    Error::MicroVmRefused {
        stage: MicroVmStage::Preflight,
        reason: MicroVmRefusal::InvalidGuestLaunchEnvironment,
    }
}

pub(crate) fn relay_failed() -> Error {
    Error::MicroVmRefused { stage: MicroVmStage::Stream, reason: MicroVmRefusal::GuestStreamClosed }
}

fn own_private_directory(path: &std::path::Path) -> Result<()> {
    let metadata = std::fs::symlink_metadata(path).map_err(|_| relay_refused())?;
    if !metadata.is_dir()
        || metadata.file_type().is_symlink()
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.permissions().mode() & 0o777 != HOST_RELAY_DIRECTORY_MODE
    {
        return Err(relay_refused());
    }
    Ok(())
}

fn own_private_socket(path: &std::path::Path) -> Result<()> {
    let metadata = std::fs::symlink_metadata(path).map_err(|_| relay_refused())?;
    if !metadata.file_type().is_socket() || metadata.uid() != unsafe { libc::geteuid() } {
        return Err(relay_refused());
    }
    Ok(())
}

pub(crate) fn private_directory() -> Result<tempfile::TempDir> {
    let root = std::env::temp_dir();
    if !root.is_absolute() {
        return Err(relay_refused());
    }
    let directory = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(HOST_RELAY_DIRECTORY_MODE))
        .tempdir_in(&root)
        .map_err(|_| relay_refused())?;
    own_private_directory(directory.path())?;
    Ok(directory)
}

pub struct HostRelayListener {
    directory: tempfile::TempDir,
    listener: tokio::net::UnixListener,
    run_id: AgentRunId,
    session_id: MicroVmSessionId,
    nonce: [u8; HOST_NONCE_BYTES],
    pub(crate) redactor: RunValueRedactor,
}

impl HostRelayListener {
    pub fn open(
        run_id: AgentRunId,
        fence: RepositoryLeaseFence,
        session_id: MicroVmSessionId,
    ) -> Result<Self> {
        let directory = private_directory()?;
        let path = directory.path().join(HOST_RELAY_SOCKET_NAME);
        if path.as_os_str().as_bytes().len() > HOST_RELAY_SOCKET_MAX_BYTES {
            return Err(Error::MicroVmRefused {
                stage: MicroVmStage::Preflight,
                reason: MicroVmRefusal::SocketPathTooLong,
            });
        }
        let listener = tokio::net::UnixListener::bind(&path).map_err(|_| relay_refused())?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(HOST_RELAY_SOCKET_MODE))
            .map_err(|_| relay_refused())?;
        own_private_socket(&path)?;
        let mut nonce = [0_u8; HOST_NONCE_BYTES];
        getrandom::fill(&mut nonce).map_err(|_| relay_refused())?;
        let hello = serde_json::to_string(&serde_json::json!({
            "runId": run_id,
            "fence": fence.get(),
            "vmId": session_id.as_str(),
            "nonce": nonce,
        }))
        .map_err(|_| relay_refused())?;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(HOST_RELAY_SOCKET_MODE)
            .open(directory.path().join(HOST_RELAY_HELLO_NAME))
            .map_err(|_| relay_refused())?;
        file.write_all(hello.as_bytes()).map_err(|_| relay_refused())?;
        Ok(Self {
            directory,
            listener,
            run_id,
            session_id,
            nonce,
            redactor: RunValueRedactor::default(),
        })
    }

    pub fn socket_path(&self) -> PathBuf {
        self.directory.path().join(HOST_RELAY_SOCKET_NAME)
    }

    pub fn environment(&self) -> Vec<(String, String)> {
        vec![(HOST_RELAY_SOCKET_ENV.to_owned(), self.socket_path().display().to_string())]
    }

    pub async fn accept(self) -> Result<McpHostChannel> {
        let (stream, _address) =
            tokio::time::timeout(HOST_RELAY_ACCEPT_TIMEOUT, self.listener.accept())
                .await
                .map_err(|_| relay_failed())?
                .map_err(|_| relay_failed())?;
        let credential = stream.peer_cred().map_err(|_| relay_failed())?;
        if credential.uid() != unsafe { libc::geteuid() } {
            return Err(relay_failed());
        }
        let stream = stream.into_std().map_err(|_| relay_failed())?;
        stream.set_nonblocking(false).map_err(|_| relay_failed())?;
        McpHostChannel::from_unix_stream(
            stream,
            self.session_id,
            self.run_id,
            self.nonce,
            self.redactor,
        )
    }
}

pub fn run_host_relay_helper() {
    let mut arguments = std::env::args_os().skip(1);
    let Some(mode) = arguments.next() else {
        return;
    };
    if mode == HOST_RELAY_ARGUMENT {
        exit_relay(relay_connect(arguments));
    }
    if mode == HOST_BUNDLE_READER_ARGUMENT {
        exit_relay(serve_conflict_bundle(arguments));
    }
}

fn exit_relay(result: Result<()>) -> ! {
    match result {
        Ok(()) => std::process::exit(0),
        Err(_) => {
            eprintln!("{HOST_RELAY_FAILURE}");
            std::process::exit(1);
        }
    }
}

fn relay_connect(mut arguments: impl Iterator<Item = OsString>) -> Result<()> {
    let socket = PathBuf::from(std::env::var_os(HOST_RELAY_SOCKET_ENV).ok_or_else(relay_refused)?);
    if arguments.next().is_some() || !socket.is_absolute() {
        return Err(relay_refused());
    }
    let directory = socket.parent().ok_or_else(relay_refused)?;
    own_private_directory(directory)?;
    let path = directory.join(HOST_RELAY_HELLO_NAME);
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&path)
        .map_err(|_| relay_refused())?;
    std::fs::remove_file(path).map_err(|_| relay_refused())?;
    let metadata = file.metadata().map_err(|_| relay_refused())?;
    if !metadata.is_file()
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.permissions().mode() & 0o777 != HOST_RELAY_SOCKET_MODE
    {
        return Err(relay_refused());
    }
    let mut hello = String::new();
    file.take(HOST_RELAY_HELLO_MAX_BYTES as u64 + 1)
        .read_to_string(&mut hello)
        .map_err(|_| relay_refused())?;
    if hello.is_empty() || hello.len() > HOST_RELAY_HELLO_MAX_BYTES || hello.contains('\n') {
        return Err(relay_refused());
    }
    let mut stream = StdUnixStream::connect(&socket).map_err(|_| relay_refused())?;
    stream.write_all(hello.as_bytes()).map_err(|_| relay_refused())?;
    stream.write_all(b"\n").map_err(|_| relay_refused())?;
    let mut upstream = stream.try_clone().map_err(|_| relay_refused())?;
    let forward = std::thread::Builder::new()
        .spawn(move || {
            std::io::copy(&mut upstream, &mut std::io::stdout())
                .map(|_| ())
                .map_err(|_| relay_failed())
        })
        .map_err(|_| relay_failed())?;
    std::io::copy(&mut std::io::stdin(), &mut stream).map_err(|_| relay_failed())?;
    stream.shutdown(std::net::Shutdown::Both).map_err(|_| relay_failed())?;
    forward.join().map_err(|_| relay_failed())??;
    Ok(())
}
