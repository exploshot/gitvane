use std::ffi::OsString;
use std::io::{BufRead, Read, Write};
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use shared_errors::{Error, Result};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{mpsc, oneshot};

pub const ANSWER_BUDGET: Duration = Duration::from_secs(2);
const SOCKET_NAME: &str = "app.sock";
const SOCKET_MODE: u32 = 0o600;
const CONNECT_RETRY: Duration = Duration::from_millis(50);
const REQUEST_LIMIT_BYTES: u64 = 16 * 1024;
const LINK_LIMIT_BYTES: usize = 2048;
const QUEUE_DEPTH: usize = 8;
const ANSWER: &str = "taken\n";
const SCHEME_SEPARATOR: &str = "://";
const WEB_SCHEMES: [&str; 2] = ["https://", "http://"];
const OPTION_PREFIX: &str = "-";
const NO_ANSWER: &str = "the running GitVane does not answer";
const SOCKET_OCCUPIED: &str = "the GitVane socket path is occupied by another file";
const OTHER_USER: &str = "the request comes from another user";
const UNREADABLE_REQUEST: &str = "the request of a second start cannot be read";
const LINK_REFUSED: &str = "only web links can be opened in GitVane";
const FOLDER_REFUSED: &str = "there is no folder at this path";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HandOver {
    Show,
    Folder(PathBuf),
    Link(String),
}

fn refused(reason: impl std::fmt::Display) -> Error {
    Error::Validation { reason: reason.to_string() }
}

impl HandOver {
    pub fn from_arguments(arguments: impl IntoIterator<Item = OsString>) -> Result<Self> {
        let given = arguments
            .into_iter()
            .find(|argument| !argument.to_string_lossy().starts_with(OPTION_PREFIX));
        let Some(given) = given else {
            return Ok(Self::Show);
        };
        match given.to_str() {
            Some(link) if link.contains(SCHEME_SEPARATOR) => Ok(Self::Link(link.to_owned())),
            _ => std::path::absolute(&given).map(Self::Folder).map_err(refused),
        }
    }

    fn validated(self) -> Result<Self> {
        match &self {
            Self::Show => Ok(self),
            Self::Folder(path) if path.is_absolute() && path.is_dir() => Ok(self),
            Self::Folder(path) => Err(refused(format!("{FOLDER_REFUSED}: {}", path.display()))),
            Self::Link(link)
                if link.len() <= LINK_LIMIT_BYTES
                    && WEB_SCHEMES.iter().any(|scheme| link.starts_with(scheme))
                    && !link.chars().any(|c| c.is_whitespace() || c.is_control()) =>
            {
                Ok(self)
            }
            Self::Link(_) => Err(refused(LINK_REFUSED)),
        }
    }
}

pub struct Incoming {
    request: Result<HandOver>,
    answered: oneshot::Sender<()>,
}

impl Incoming {
    pub fn answer(self) -> Result<HandOver> {
        if self.answered.send(()).is_err() {
            tracing::debug!("the second start left before the answer");
        }
        self.request
    }
}

pub fn hand_over(data_dir: &Path, request: &HandOver, budget: Duration) -> Result<()> {
    let deadline = Instant::now() + budget;
    let left = || {
        deadline
            .checked_duration_since(Instant::now())
            .filter(|left| !left.is_zero())
            .ok_or_else(|| refused(NO_ANSWER))
    };
    let socket = data_dir.join(SOCKET_NAME);
    let mut stream = loop {
        match std::os::unix::net::UnixStream::connect(&socket) {
            Ok(stream) => break stream,
            Err(error) => {
                tracing::debug!(%error, "the running app is not reachable yet");
                std::thread::sleep(CONNECT_RETRY.min(left()?));
            }
        }
    };
    let mut line = serde_json::to_string(request).map_err(refused)?;
    line.push('\n');
    stream.set_write_timeout(Some(left()?)).map_err(refused)?;
    stream.write_all(line.as_bytes()).map_err(refused)?;
    stream.set_read_timeout(Some(left()?)).map_err(refused)?;
    let mut answer = String::new();
    std::io::BufReader::new(stream.take(REQUEST_LIMIT_BYTES))
        .read_line(&mut answer)
        .map_err(refused)?;
    if answer == ANSWER { Ok(()) } else { Err(refused(NO_ANSWER)) }
}

pub fn listen(data_dir: &Path) -> Result<mpsc::Receiver<Incoming>> {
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
    let (requests, received) = mpsc::channel(QUEUE_DEPTH);
    tokio::spawn(async move {
        loop {
            match listener.accept().await {
                Ok((stream, _)) => {
                    let requests = requests.clone();
                    tokio::spawn(async move {
                        if let Err(error) = converse(stream, requests).await {
                            tracing::warn!(%error, "a second start was not served");
                        }
                    });
                }
                Err(error) => {
                    tracing::warn!(%error, "second starts are no longer heard");
                    return;
                }
            }
        }
    });
    Ok(received)
}

async fn converse(mut stream: UnixStream, requests: mpsc::Sender<Incoming>) -> Result<()> {
    if stream.peer_cred().map_err(refused)?.uid() != unsafe { libc::geteuid() } {
        return Err(refused(OTHER_USER));
    }
    let mut line = String::new();
    let mut reader = tokio::io::BufReader::new((&mut stream).take(REQUEST_LIMIT_BYTES));
    tokio::time::timeout(ANSWER_BUDGET, reader.read_line(&mut line))
        .await
        .map_err(refused)?
        .map_err(refused)?;
    let request = serde_json::from_str::<HandOver>(&line)
        .map_err(|_| refused(UNREADABLE_REQUEST))
        .and_then(HandOver::validated);
    let (answered, answer) = oneshot::channel();
    requests.send(Incoming { request, answered }).await.map_err(refused)?;
    answer.await.map_err(refused)?;
    stream.write_all(ANSWER.as_bytes()).await.map_err(refused)
}
