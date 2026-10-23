use agents::microvm::task_protocol::{GuestTaskProtocol, write_request};
use agents::{
    ContainedFuture, ContainedVmLaunch, ContainedWorkerBackend, ContainedWorkerSession, GuestTask,
};
use sha2::{Digest, Sha256};
use shared_errors::{Error, MicroVmRefusal, MicroVmSessionId, MicroVmStage, Result, WorkerResult};
use shared_types::guest_manifest::decode_guest_manifest;
use shared_types::microvm::{EventBytes, SessionEvent, TeardownReport};
use std::ffi::OsStr;
use std::io::Cursor;
use std::path::Path;
use std::sync::Arc;

const APP_DATA_DIRECTORY: &str = "gitvane-data";
const GUEST_DIRECTORY: &str = "guest-image";
const MANIFEST_FILE: &str = "manifest.json";
const SESSION_ID: &str = "0123456789abcdef0123456789abcdef";
const ACKNOWLEDGEMENT: &[u8] = b"ACK1";
const GUEST_OUTPUT: &str = "guest ready\n";
const FIRST_SEQUENCE: u64 = 1;

struct Backend;

struct Session {
    id: MicroVmSessionId,
    protocol: GuestTaskProtocol,
    channel: Cursor<Vec<u8>>,
    request: Vec<u8>,
    emitted: bool,
}

pub fn load(config_directory: &Path) -> Option<Result<Arc<dyn ContainedWorkerBackend>>> {
    let expected_digest = std::env::var_os(gitvane_daemon::TEST_GUEST_MANIFEST_DIGEST_ENV)?;
    Some((|| {
        let manifest = config_directory
            .parent()
            .ok_or_else(|| artifact_error(MicroVmRefusal::InvalidGuestDigest))?
            .join(APP_DATA_DIRECTORY)
            .join(GUEST_DIRECTORY)
            .join(MANIFEST_FILE);
        let bytes = match std::fs::read(&manifest) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err(artifact_error(MicroVmRefusal::GuestLayerUnavailable));
            }
            Err(_) => return Err(artifact_error(MicroVmRefusal::InvalidGuestDigest)),
        };
        let digest = format!("{:x}", Sha256::digest(&bytes));
        if expected_digest.as_os_str() != OsStr::new(&digest)
            || decode_guest_manifest(&bytes).is_err()
        {
            return Err(artifact_error(MicroVmRefusal::InvalidGuestDigest));
        }
        Ok(Arc::new(Backend) as Arc<dyn ContainedWorkerBackend>)
    })())
}

fn artifact_error(reason: MicroVmRefusal) -> Error {
    Error::MicroVmRefused { stage: MicroVmStage::Artifact, reason }
}

fn session_id() -> Result<MicroVmSessionId> {
    MicroVmSessionId::try_from(SESSION_ID.to_owned())
}

fn report() -> Result<TeardownReport> {
    Ok(TeardownReport {
        session_id: session_id()?,
        scratch_usage: shared_types::microvm::ScratchUsage::NotMeasured,
        guest_stopped: true,
        sidecars_reaped: true,
        mounts_released: true,
        overlay_removed: true,
        residue: Vec::new(),
    })
}

impl ContainedWorkerBackend for Backend {
    fn preflight(&self, _task: &GuestTask) -> WorkerResult<()> {
        Ok(())
    }

    fn session_id(&self) -> Result<MicroVmSessionId> {
        session_id()
    }

    fn start(
        &self,
        id: MicroVmSessionId,
        _launch: ContainedVmLaunch,
    ) -> ContainedFuture<'_, Box<dyn ContainedWorkerSession>> {
        Box::pin(async move {
            let mut channel = u32::try_from(ACKNOWLEDGEMENT.len())
                .map_err(|_| artifact_error(MicroVmRefusal::InvalidGuestProtocol))?
                .to_be_bytes()
                .to_vec();
            channel.extend_from_slice(ACKNOWLEDGEMENT);
            Ok(Box::new(Session {
                id,
                protocol: GuestTaskProtocol::new(),
                channel: Cursor::new(channel),
                request: Vec::new(),
                emitted: false,
            }) as Box<dyn ContainedWorkerSession>)
        })
    }

    fn stop_start(&self, _id: MicroVmSessionId) -> ContainedFuture<'_, TeardownReport> {
        Box::pin(async { report() })
    }

    fn force_stop(&self, _id: &MicroVmSessionId) -> Result<()> {
        Ok(())
    }
}

impl ContainedWorkerSession for Session {
    fn session_id(&self) -> MicroVmSessionId {
        self.id.clone()
    }

    fn acknowledge(&mut self, task: &GuestTask) -> ContainedFuture<'_, ()> {
        let written = write_request(&mut self.request, task);
        Box::pin(async move {
            written?;
            self.protocol.acknowledge(&mut self.channel)
        })
    }

    fn next_event(&mut self) -> ContainedFuture<'_, Option<SessionEvent>> {
        Box::pin(async move {
            if self.emitted {
                return std::future::pending().await;
            }
            self.emitted = true;
            Ok(Some(SessionEvent::Stdout {
                sequence: FIRST_SEQUENCE,
                bytes: EventBytes::try_from(GUEST_OUTPUT.as_bytes().to_vec())?,
            }))
        })
    }

    fn stop(&mut self) -> ContainedFuture<'_, TeardownReport> {
        Box::pin(async { report() })
    }
}
