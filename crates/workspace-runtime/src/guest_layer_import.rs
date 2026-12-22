use crate::guest_layers::{
    BASE_LAYER_NAME, host_architecture, pinned_artifact, refused, status, worker_failed,
};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use shared_errors::{Error, MicroVmRefusal, Result};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use store::guest_layer_cache::{GuestLayerCache, GuestLayerImport};

pub const IMPORT_CHUNK_BYTES: usize = 192 * 1024;
const IMPORT_CHUNK_BASE64_BYTES: usize = IMPORT_CHUNK_BYTES.div_ceil(3) * 4;
const SESSION_IDLE_LIMIT: Duration = Duration::from_secs(900);
const SESSION_REPLACEABLE_AFTER: Duration = Duration::from_secs(60);
const TOKEN_BYTES: usize = 16;
const CHUNK_TOO_LARGE: &str = "guest layer import chunk exceeds the size cap";
const INVALID_ENCODING: &str = "guest layer import chunk is not valid base64";
const BLOB_TOO_LARGE: &str = "guest layer import blob exceeds the size cap";
const TOKEN_UNAVAILABLE: &str = "guest layer import token generation failed";
const UNKNOWN_SESSION: &str = "guest layer import session is unknown or expired";

pub struct StartedImport {
    pub token: String,
    pub needed: Vec<String>,
}

pub struct ImportSession {
    import: Arc<GuestLayerImport>,
    appending: Arc<tokio::sync::Mutex<()>>,
    last_used: Instant,
}

impl ImportSession {
    fn is_replaceable(&self) -> bool {
        self.last_used.elapsed() >= SESSION_REPLACEABLE_AFTER && self.appending.try_lock().is_ok()
    }

    pub fn name(&self) -> &str {
        self.import.name()
    }

    pub fn root(&self) -> &Path {
        self.import.root()
    }

    pub async fn discard(self, data_dir: &Path) -> Result<()> {
        let root = data_dir.to_path_buf();
        let appended = self.appending.lock_owned().await;
        tokio::task::spawn_blocking(move || {
            let _appended = appended;
            GuestLayerCache::new(&root)?.discard_import(&self.import)
        })
        .await
        .map_err(|_| worker_failed())?
    }
}

#[derive(Default)]
pub struct LayerImports {
    sessions: Mutex<BTreeMap<String, ImportSession>>,
}

impl LayerImports {
    pub fn expire(&self) -> Result<()> {
        self.live().map(|_| ())
    }

    pub async fn begin(
        &self,
        data_dir: &Path,
        name: &str,
        layer_blob_count: fn(&str) -> Result<usize>,
    ) -> Result<StartedImport> {
        pinned_artifact(host_architecture()?, name)?;
        let mut needed = Vec::new();
        let mut max_blobs = 0;
        for layer in status(data_dir).await? {
            if !layer.installed && (layer.name == BASE_LAYER_NAME || layer.name == name) {
                max_blobs += layer_blob_count(&layer.name)?;
                needed.push(layer.pinned_digest);
            }
        }
        {
            let mut sessions = self.live()?;
            let existing = sessions
                .iter()
                .find(|(_, session)| session.name() == name)
                .map(|(token, session)| (token.clone(), session.is_replaceable()));
            if let Some((token, replaceable)) = existing {
                if !replaceable {
                    return Err(refused(MicroVmRefusal::GuestLayerInUse));
                }
                sessions.remove(&token);
            }
        }
        let root = data_dir.to_path_buf();
        let owned = name.to_owned();
        let import = tokio::task::spawn_blocking(move || {
            GuestLayerCache::new(&root)?.begin_import(&owned, max_blobs)
        })
        .await
        .map_err(|_| worker_failed())??;
        let mut random = [0_u8; TOKEN_BYTES];
        getrandom::fill(&mut random)
            .map_err(|_| Error::Validation { reason: TOKEN_UNAVAILABLE.to_owned() })?;
        let token = random.iter().map(|byte| format!("{byte:02x}")).collect::<String>();
        self.live()?.insert(
            token.clone(),
            ImportSession {
                import: Arc::new(import),
                appending: Arc::default(),
                last_used: Instant::now(),
            },
        );
        Ok(StartedImport { token, needed })
    }

    pub async fn append(
        &self,
        data_dir: &Path,
        token: &str,
        digest: String,
        offset: u64,
        encoded: String,
        max_blob_bytes: u64,
    ) -> Result<()> {
        if encoded.len() > IMPORT_CHUNK_BASE64_BYTES {
            return Err(Error::Validation { reason: CHUNK_TOO_LARGE.to_owned() });
        }
        let bytes = STANDARD
            .decode(encoded)
            .map_err(|_| Error::Validation { reason: INVALID_ENCODING.to_owned() })?;
        if offset.checked_add(bytes.len() as u64).is_none_or(|end| end > max_blob_bytes) {
            return Err(Error::Validation { reason: BLOB_TOO_LARGE.to_owned() });
        }
        let (import, appending) = {
            let mut sessions = self.live()?;
            let session = sessions
                .get_mut(token)
                .ok_or_else(|| Error::Validation { reason: UNKNOWN_SESSION.to_owned() })?;
            session.last_used = Instant::now();
            (Arc::clone(&session.import), Arc::clone(&session.appending))
        };
        let root = data_dir.to_path_buf();
        let appending = appending.lock_owned().await;
        tokio::task::spawn_blocking(move || {
            let _appending = appending;
            GuestLayerCache::new(&root)?.append_import(&import, &digest, offset, &bytes)
        })
        .await
        .map_err(|_| worker_failed())?
    }

    pub fn take(&self, token: &str) -> Result<ImportSession> {
        self.live()?
            .remove(token)
            .ok_or_else(|| Error::Validation { reason: UNKNOWN_SESSION.to_owned() })
    }

    fn live(&self) -> Result<MutexGuard<'_, BTreeMap<String, ImportSession>>> {
        let mut sessions = self.sessions.lock().map_err(|_| worker_failed())?;
        sessions.retain(|_, session| session.last_used.elapsed() < SESSION_IDLE_LIMIT);
        Ok(sessions)
    }
}
