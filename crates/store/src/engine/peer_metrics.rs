use std::{
    fs::{self, DirBuilder},
    io,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
};

use shared_errors::Error;

use super::metrics::{MetricsSnapshot, PeerMetrics};
use crate::error::{store_err, store_failure};

const PEER_DIRECTORY_EXTENSION: &str = "peers";
const PEER_FILE_EXTENSION: &str = "json";
const PEER_STAGING_EXTENSION: &str = "tmp";
const PEER_DIRECTORY_MODE: u32 = 0o700;
const PEER_SUBJECT: &str = "engine_peer_metrics";

#[derive(Debug, Clone)]
pub struct PeerDirectory(PathBuf);

impl PeerDirectory {
    pub fn beside(engine_path: &Path) -> Self {
        Self(engine_path.with_extension(PEER_DIRECTORY_EXTENSION))
    }

    pub(super) fn publish(&self, snapshot: &MetricsSnapshot) -> Result<(), Error> {
        DirBuilder::new()
            .recursive(true)
            .mode(PEER_DIRECTORY_MODE)
            .create(&self.0)
            .map_err(store_err("create_directory", PEER_SUBJECT))?;
        let staging = self.file(PEER_STAGING_EXTENSION);
        let encoded = serde_json::to_vec(snapshot).map_err(store_err("encode", PEER_SUBJECT))?;
        fs::write(&staging, encoded).map_err(store_err("write", PEER_SUBJECT))?;
        fs::rename(&staging, self.file(PEER_FILE_EXTENSION))
            .map_err(store_err("rename", PEER_SUBJECT))
    }

    pub(super) fn retire(&self) -> Result<(), Error> {
        match fs::remove_file(self.file(PEER_FILE_EXTENSION)) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(store_err("remove", PEER_SUBJECT)(error)),
        }
    }

    pub fn read(&self) -> Result<Vec<PeerMetrics>, Error> {
        let entries = match fs::read_dir(&self.0) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(store_err("read_directory", PEER_SUBJECT)(error)),
        };
        let mut peers = Vec::new();
        for entry in entries {
            let path = entry.map_err(store_err("read_entry", PEER_SUBJECT))?.path();
            if path.extension().is_some_and(|extension| extension == PEER_FILE_EXTENSION) {
                peers.push(read_peer(&path)?);
            }
        }
        Ok(peers)
    }

    fn file(&self, extension: &str) -> PathBuf {
        self.0.join(std::process::id().to_string()).with_extension(extension)
    }
}

fn read_peer(path: &Path) -> Result<PeerMetrics, Error> {
    let process_id = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .and_then(|stem| stem.parse::<u32>().ok())
        .ok_or_else(|| {
            store_failure("decode_peer_name", PEER_SUBJECT, &path.display().to_string())
        })?;
    let bytes = fs::read(path).map_err(store_err("read", PEER_SUBJECT))?;
    let metrics = serde_json::from_slice(&bytes).map_err(store_err("decode", PEER_SUBJECT))?;
    Ok(PeerMetrics { process_id, metrics })
}
