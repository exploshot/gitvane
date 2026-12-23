use crate::RepositoryLeaseFence;
use crate::microvm::protocol::HOST_NONCE_BYTES;
use crate::microvm::session::McpHostChannel;
use shared_errors::{Error, MicroVmRefusal, MicroVmSessionId, MicroVmStage, Result};
use shared_types::agent_runtime::AgentRunId;
use std::ffi::OsStr;
use std::io::Write as _;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::os::unix::net::UnixStream as StdUnixStream;
use std::path::PathBuf;
use std::time::Duration;

const HOST_RELAY_SOCKET_ENV: &str = "GITVANE_HOST_RELAY_SOCKET";
const HOST_RELAY_HELLO_ENV: &str = "GITVANE_HOST_RELAY_HELLO";
const HOST_RELAY_SOCKET_NAME: &str = "r";
const HOST_RELAY_DIRECTORY_MODE: u32 = 0o700;
const HOST_RELAY_SOCKET_MODE: u32 = 0o600;
const HOST_RELAY_SOCKET_MAX_BYTES: usize = 103;
const HOST_RELAY_HELLO_MAX_BYTES: usize = 1024;
const HOST_RELAY_ACCEPT_TIMEOUT: Duration = Duration::from_secs(20);

fn relay_refused() -> Error {
    Error::MicroVmRefused {
        stage: MicroVmStage::Preflight,
        reason: MicroVmRefusal::InvalidGuestLaunchEnvironment,
    }
}

fn relay_failed() -> Error {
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

pub struct HostRelayListener {
    directory: tempfile::TempDir,
    listener: tokio::net::UnixListener,
    run_id: AgentRunId,
    session_id: MicroVmSessionId,
    nonce: [u8; HOST_NONCE_BYTES],
    hello: String,
}

impl HostRelayListener {
    pub fn open(
        run_id: AgentRunId,
        fence: RepositoryLeaseFence,
        session_id: MicroVmSessionId,
    ) -> Result<Self> {
        let root = match std::env::var_os("XDG_RUNTIME_DIR") {
            Some(root) => PathBuf::from(root),
            None => std::env::temp_dir(),
        };
        let directory = tempfile::Builder::new()
            .permissions(std::fs::Permissions::from_mode(HOST_RELAY_DIRECTORY_MODE))
            .tempdir_in(&root)
            .map_err(|_| relay_refused())?;
        own_private_directory(directory.path())?;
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
        Ok(Self { directory, listener, run_id, session_id, nonce, hello })
    }

    pub fn socket_path(&self) -> PathBuf {
        self.directory.path().join(HOST_RELAY_SOCKET_NAME)
    }

    pub fn environment(&self) -> Vec<(String, String)> {
        vec![
            (HOST_RELAY_SOCKET_ENV.to_owned(), self.socket_path().display().to_string()),
            (HOST_RELAY_HELLO_ENV.to_owned(), self.hello.clone()),
        ]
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
        McpHostChannel::from_unix_stream(stream, self.session_id, self.run_id, self.nonce)
    }
}

pub fn run_host_relay_helper() {
    let Some(socket) = std::env::var_os(HOST_RELAY_SOCKET_ENV) else {
        return;
    };
    let Some(hello) = std::env::var_os(HOST_RELAY_HELLO_ENV) else {
        std::process::exit(1);
    };
    if std::env::args_os().len() != 1 {
        std::process::exit(1);
    }
    std::process::exit(i32::from(relay_connect(std::path::Path::new(&socket), &hello).is_err()));
}

fn relay_connect(socket: &std::path::Path, hello: &OsStr) -> Result<()> {
    let hello = hello.to_str().ok_or_else(relay_refused)?;
    if hello.is_empty() || hello.len() > HOST_RELAY_HELLO_MAX_BYTES || hello.contains('\n') {
        return Err(relay_refused());
    }
    let mut stream = StdUnixStream::connect(socket).map_err(|_| relay_refused())?;
    stream.write_all(hello.as_bytes()).map_err(|_| relay_refused())?;
    stream.write_all(b"\n").map_err(|_| relay_refused())?;
    let mut upstream = stream.try_clone().map_err(|_| relay_refused())?;
    let forward = std::thread::spawn(move || {
        let _ = std::io::copy(&mut upstream, &mut std::io::stdout());
    });
    let _ = std::io::copy(&mut std::io::stdin(), &mut stream);
    let _ = stream.shutdown(std::net::Shutdown::Both);
    let _ = forward.join();
    Ok(())
}
