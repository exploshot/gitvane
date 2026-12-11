use std::fs;
use std::io::{BufReader, Write};
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;
use shared_errors::{Error, Result};
use tokio::sync::{mpsc, oneshot};

use super::protocol::{ReadFailure, Rejection, Request, read_request_line, reply_line};

const SOCKET_DIRECTORY: &str = "qa-bridge";
const SOCKET_FILE: &str = "bridge.sock";
const DIRECTORY_MODE: u32 = 0o700;
const SOCKET_MODE: u32 = 0o600;
const JOB_QUEUE_DEPTH: usize = 8;
const CLIENT_READ_TIMEOUT: Duration = Duration::from_secs(10);
const SOCKET_PATH_LIMIT_BYTES: usize = 100;
const SERVER_THREAD: &str = "qa-bridge";

pub struct Job {
    pub request: Request,
    pub reply: oneshot::Sender<std::result::Result<Value, Rejection>>,
}

fn unavailable(reason: impl std::fmt::Display) -> Error {
    Error::Validation { reason: format!("qa bridge: {reason}") }
}

pub fn bridge_directory(data_dir: &Path) -> PathBuf {
    data_dir.join(SOCKET_DIRECTORY)
}

pub fn serve(data_dir: &Path) -> Result<mpsc::Receiver<Job>> {
    let directory = bridge_directory(data_dir);
    fs::DirBuilder::new()
        .recursive(true)
        .mode(DIRECTORY_MODE)
        .create(&directory)
        .map_err(unavailable)?;
    fs::set_permissions(&directory, fs::Permissions::from_mode(DIRECTORY_MODE))
        .map_err(unavailable)?;
    let socket = directory.join(SOCKET_FILE);
    if socket.as_os_str().len() > SOCKET_PATH_LIMIT_BYTES {
        return Err(unavailable(format!(
            "socket path exceeds {SOCKET_PATH_LIMIT_BYTES} bytes: {}",
            socket.display()
        )));
    }
    match fs::symlink_metadata(&socket) {
        Ok(metadata) if metadata.file_type().is_socket() => {
            if UnixStream::connect(&socket).is_ok() {
                return Err(unavailable("another bridge is already listening"));
            }
            fs::remove_file(&socket).map_err(unavailable)?
        }
        Ok(_) => return Err(unavailable("socket path is occupied by a non-socket")),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(unavailable(error)),
    }
    let listener = UnixListener::bind(&socket).map_err(unavailable)?;
    fs::set_permissions(&socket, fs::Permissions::from_mode(SOCKET_MODE)).map_err(unavailable)?;
    tracing::info!(socket = %socket.display(), "qa bridge listening");
    let (jobs, receiver) = mpsc::channel(JOB_QUEUE_DEPTH);
    std::thread::Builder::new()
        .name(SERVER_THREAD.to_owned())
        .spawn(move || accept_loop(listener, jobs, directory))
        .map_err(unavailable)?;
    Ok(receiver)
}

fn accept_loop(listener: UnixListener, jobs: mpsc::Sender<Job>, directory: PathBuf) {
    for stream in listener.incoming() {
        match stream {
            Ok(stream) => {
                if let Err(error) = converse(stream, &jobs, &directory) {
                    tracing::warn!(%error, "qa bridge connection ended");
                }
            }
            Err(error) => tracing::warn!(%error, "qa bridge accept failed"),
        }
    }
}

fn converse(stream: UnixStream, jobs: &mpsc::Sender<Job>, directory: &Path) -> std::io::Result<()> {
    stream.set_read_timeout(Some(CLIENT_READ_TIMEOUT))?;
    let mut writer = stream.try_clone()?;
    let mut reader = BufReader::new(stream);
    loop {
        let outcome = match read_request_line(&mut reader) {
            Ok(None) => return Ok(()),
            Ok(Some(line)) => {
                Request::parse(&line, directory).and_then(|request| submit(request, jobs))
            }
            Err(ReadFailure::Io(error)) => return Err(error),
            Err(ReadFailure::Rejected(rejection)) => {
                write_reply(&mut writer, &Err(rejection))?;
                return Ok(());
            }
        };
        write_reply(&mut writer, &outcome)?;
    }
}

fn submit(request: Request, jobs: &mpsc::Sender<Job>) -> std::result::Result<Value, Rejection> {
    let (reply, answer) = oneshot::channel();
    jobs.blocking_send(Job { request, reply }).map_err(|_| Rejection::WindowGone)?;
    answer.blocking_recv().map_err(|_| Rejection::WindowGone)?
}

fn write_reply(
    writer: &mut UnixStream,
    outcome: &std::result::Result<Value, Rejection>,
) -> std::io::Result<()> {
    let line = reply_line(outcome).map_err(std::io::Error::other)?;
    writeln!(writer, "{line}")
}
