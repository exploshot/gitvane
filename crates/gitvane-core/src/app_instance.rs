use std::io::{Read, Write};
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::path::Path;
use std::time::{Duration, Instant};

use shared_errors::{AgentBusRejection, Error, Result};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::mpsc;

const ANSWER_BUDGET: Duration = Duration::from_secs(2);
const RETRY: Duration = Duration::from_millis(50);
const SOCKET_NAME: &str = "app.sock";
const SOCKET_MODE: u32 = 0o600;
const QUEUE_DEPTH: usize = 8;
const ANSWER: &[u8] = b"\n";
const SOCKET_OCCUPIED: &str = "the GitVane socket path is occupied by another file";

pub struct Knock(UnixStream);

impl Knock {
    pub fn answer(self) {
        if let Err(error) = self.0.into_std().and_then(|mut stream| stream.write_all(ANSWER)) {
            tracing::debug!(%error, "the second start left before the answer");
        }
    }
}

pub fn claim<T>(data_dir: &Path, mut open: impl FnMut() -> Result<T>) -> Result<Option<T>> {
    let deadline = Instant::now() + ANSWER_BUDGET;
    loop {
        let busy = match open() {
            Err(error @ Error::AgentBus { reason: AgentBusRejection::GuiOwnerBusy }) => error,
            opened => return opened.map(Some),
        };
        match std::os::unix::net::UnixStream::connect(data_dir.join(SOCKET_NAME)) {
            Ok(stream) => return if answered(stream) { Ok(None) } else { Err(busy) },
            Err(error) if Instant::now() < deadline => {
                tracing::debug!(%error, "the running app is not reachable yet");
                std::thread::sleep(RETRY);
            }
            Err(error) => {
                tracing::warn!(%error, "no running app answered");
                return Err(busy);
            }
        }
    }
}

fn answered(mut stream: std::os::unix::net::UnixStream) -> bool {
    stream
        .set_read_timeout(Some(ANSWER_BUDGET))
        .and_then(|()| stream.read_exact(&mut [0; ANSWER.len()]))
        .inspect_err(|error| tracing::warn!(%error, "the running app does not answer"))
        .is_ok()
}

fn refused(reason: impl std::fmt::Display) -> Error {
    Error::Validation { reason: reason.to_string() }
}

pub fn listen(data_dir: &Path) -> Result<mpsc::Receiver<Knock>> {
    let socket = data_dir.join(SOCKET_NAME);
    match std::fs::symlink_metadata(&socket) {
        Ok(metadata) if metadata.file_type().is_socket() => {
            std::fs::remove_file(&socket).map_err(refused)?
        }
        Ok(_) => return Err(refused(SOCKET_OCCUPIED)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(refused(error)),
    }
    let listener = UnixListener::bind(&socket).map_err(refused)?;
    std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(SOCKET_MODE))
        .map_err(refused)?;
    let (knocks, heard) = mpsc::channel(QUEUE_DEPTH);
    tokio::spawn(async move {
        loop {
            let stream = match listener.accept().await {
                Ok((stream, _)) => stream,
                Err(error) => return tracing::warn!(%error, "second starts are no longer heard"),
            };
            let own = stream.peer_cred().is_ok_and(|peer| peer.uid() == unsafe { libc::geteuid() });
            if own && knocks.send(Knock(stream)).await.is_err() {
                return;
            }
        }
    });
    Ok(heard)
}
