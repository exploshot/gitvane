use std::path::{Path, PathBuf};
use std::sync::Arc;

use shared_errors::{Error, Result};
use shared_types::ReviewRepositoryProgress;

use crate::review_precompute::ReviewPrecomputeQueue;

pub const REVIEW_PROGRESS_SOCKET_NAME: &str = "review-progress.sock";
const MAX_PROGRESS_REQUEST_BYTES: usize = 4_096;
const MAX_PROGRESS_RESPONSE_BYTES: usize = 4_096;
const PROGRESS_WIRE_ERROR: &str = "review progress source is unavailable";
#[cfg(unix)]
const PROGRESS_QUERY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);

fn unavailable() -> Error {
    Error::Ipc { detail: PROGRESS_WIRE_ERROR.to_owned() }
}

pub fn socket_path(app_data_dir: &Path) -> PathBuf {
    app_data_dir.join(REVIEW_PROGRESS_SOCKET_NAME)
}

#[cfg(unix)]
pub async fn serve(path: PathBuf, queue: Arc<ReviewPrecomputeQueue>) -> Result<()> {
    use tokio::net::UnixListener;

    match std::fs::remove_file(&path) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return Err(unavailable()),
    }
    let listener = UnixListener::bind(&path).map_err(|_| unavailable())?;
    loop {
        let (stream, _) = listener.accept().await.map_err(|_| unavailable())?;
        let queue = Arc::clone(&queue);
        tokio::spawn(async move {
            if let Err(error) = serve_one(stream, queue).await {
                eprintln!("{error}");
            }
        });
    }
}

#[cfg(unix)]
async fn serve_one(
    mut stream: tokio::net::UnixStream,
    queue: Arc<ReviewPrecomputeQueue>,
) -> Result<()> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let length = stream.read_u32().await.map_err(|_| unavailable())? as usize;
    if length > MAX_PROGRESS_REQUEST_BYTES {
        return Err(unavailable());
    }
    let mut payload = vec![0; length];
    stream.read_exact(&mut payload).await.map_err(|_| unavailable())?;
    let (key, head): (String, String) =
        serde_json::from_slice(&payload).map_err(|_| unavailable())?;
    let progress = queue.progress(&key, &head)?;
    let body = serde_json::to_vec(&progress).map_err(|_| unavailable())?;
    let size = u32::try_from(body.len()).map_err(|_| unavailable())?;
    if body.len() > MAX_PROGRESS_RESPONSE_BYTES {
        return Err(unavailable());
    }
    stream.write_u32(size).await.map_err(|_| unavailable())?;
    stream.write_all(&body).await.map_err(|_| unavailable())?;
    Ok(())
}

#[cfg(unix)]
pub async fn query(
    app_data_dir: &Path,
    key: &str,
    head: &str,
) -> Result<Option<ReviewRepositoryProgress>> {
    tokio::time::timeout(PROGRESS_QUERY_TIMEOUT, query_inner(app_data_dir, key, head))
        .await
        .map_err(|_| unavailable())?
}

#[cfg(unix)]
async fn query_inner(
    app_data_dir: &Path,
    key: &str,
    head: &str,
) -> Result<Option<ReviewRepositoryProgress>> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::UnixStream;

    let mut stream = match UnixStream::connect(socket_path(app_data_dir)).await {
        Ok(stream) => stream,
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::NotFound
                    | std::io::ErrorKind::ConnectionRefused
                    | std::io::ErrorKind::AddrNotAvailable
            ) =>
        {
            return Ok(None);
        }
        Err(_) => return Err(unavailable()),
    };
    let request = serde_json::to_vec(&(key, head)).map_err(|_| unavailable())?;
    if request.len() > MAX_PROGRESS_REQUEST_BYTES {
        return Err(unavailable());
    }
    stream
        .write_u32(u32::try_from(request.len()).map_err(|_| unavailable())?)
        .await
        .map_err(|_| unavailable())?;
    stream.write_all(&request).await.map_err(|_| unavailable())?;
    let length = stream.read_u32().await.map_err(|_| unavailable())? as usize;
    if length > MAX_PROGRESS_RESPONSE_BYTES {
        return Err(unavailable());
    }
    let mut body = vec![0; length];
    stream.read_exact(&mut body).await.map_err(|_| unavailable())?;
    serde_json::from_slice(&body).map_err(|_| unavailable())
}

#[cfg(not(unix))]
pub async fn query(
    _app_data_dir: &Path,
    _key: &str,
    _head: &str,
) -> Result<Option<ReviewRepositoryProgress>> {
    Ok(None)
}
