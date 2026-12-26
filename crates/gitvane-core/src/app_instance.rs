use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::{Duration, Instant};

use shared_errors::{AgentBusRejection, Error, Result};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::mpsc;

const WAIT_BUDGET: Duration = Duration::from_secs(10);
const RETRY: Duration = Duration::from_millis(50);
const SOCKET_NAME: &str = "app.sock";
const SOCKET_MODE: u32 = 0o600;
const QUEUE_DEPTH: usize = 8;
const ANSWER: &[u8] = b"\n";

pub struct Knock(UnixStream);

impl Knock {
    pub fn answer(self) {
        if let Err(error) = self.0.into_std().and_then(|mut stream| stream.write_all(ANSWER)) {
            tracing::debug!(%error, "the second start left before the answer");
        }
    }
}

pub fn claim<T>(data_dir: &Path, mut open: impl FnMut() -> Result<T>) -> Result<Option<T>> {
    let deadline = Instant::now() + WAIT_BUDGET;
    loop {
        let busy = match open() {
            Err(error @ Error::AgentBus { reason: AgentBusRejection::GuiOwnerBusy }) => error,
            opened => return opened.map(Some),
        };
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(busy);
        }
        if std::os::unix::net::UnixStream::connect(data_dir.join(SOCKET_NAME))
            .is_ok_and(|stream| answered(stream, left))
        {
            return Ok(None);
        }
        std::thread::sleep(RETRY.min(left));
    }
}

fn answered(mut stream: std::os::unix::net::UnixStream, left: Duration) -> bool {
    stream
        .set_read_timeout(Some(left))
        .and_then(|()| stream.read_exact(&mut [0; ANSWER.len()]))
        .inspect_err(|error| tracing::debug!(%error, "the running app did not answer"))
        .is_ok()
}

fn refused(reason: impl std::fmt::Display) -> Error {
    Error::Validation { reason: reason.to_string() }
}

pub fn listen(data_dir: &Path) -> Result<mpsc::Receiver<Knock>> {
    let socket = data_dir.join(SOCKET_NAME);
    if let Err(error) = std::fs::remove_file(&socket)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        return Err(refused(error));
    }
    let listener = UnixListener::bind(&socket).map_err(refused)?;
    std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(SOCKET_MODE))
        .map_err(refused)?;
    let (knocks, heard) = mpsc::channel(QUEUE_DEPTH);
    tokio::spawn(async move {
        loop {
            let stream = match listener.accept().await {
                Ok((stream, _)) => stream,
                Err(error) => {
                    tracing::warn!(%error, "a second start could not be accepted");
                    tokio::time::sleep(RETRY).await;
                    continue;
                }
            };
            let own = stream.peer_cred().is_ok_and(|peer| peer.uid() == unsafe { libc::geteuid() });
            if own && knocks.send(Knock(stream)).await.is_err() {
                return;
            }
        }
    });
    Ok(heard)
}
