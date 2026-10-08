use std::collections::BTreeMap;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use shared_errors::{Error, Result};
use shared_types::preview::{
    MAX_PREVIEW_ADAPTER_INSTANCES, MAX_PREVIEW_ADAPTER_MESSAGE_BYTES, MAX_PREVIEW_ADAPTER_ROUTES,
    MAX_PREVIEW_ID_BYTES, PREVIEW_ADAPTER_HOST_CAPABILITIES, PREVIEW_ADAPTER_PROTOCOL_VERSION,
    PreviewAdapterBuildMode, PreviewAdapterCapability, PreviewAdapterEnvelope,
    PreviewAdapterMessage, PreviewAdapterSnapshot, PreviewAdapterStatus, PreviewRenderedInstance,
    PreviewRouteCandidate, PreviewSourceLocation, validate_preview_path,
};

const INVALID_ADAPTER_MESSAGE: &str = "invalid preview adapter message";
const MAX_ADAPTER_VERSION_BYTES: usize = 64;

fn invalid() -> Error {
    Error::Validation { reason: INVALID_ADAPTER_MESSAGE.to_owned() }
}

fn empty_snapshot(status: PreviewAdapterStatus) -> PreviewAdapterSnapshot {
    PreviewAdapterSnapshot {
        status,
        adapter_name: None,
        adapter_version: None,
        build_mode: None,
        capabilities: Vec::new(),
        instances: Vec::new(),
        route_candidates: Vec::new(),
    }
}

fn valid_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_PREVIEW_ID_BYTES
        && value.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"._:-".contains(&byte))
}

fn validate_source(root: &Path, source: &PreviewSourceLocation) -> Result<()> {
    validate_preview_path(&source.path).map_err(|_| invalid())?;
    if source.path == "." || source.line == 0 || source.column == 0 {
        return Err(invalid());
    }
    let source_path = root.join(&source.path).canonicalize().map_err(|_| invalid())?;
    if !source_path.starts_with(root) || !source_path.is_file() {
        return Err(invalid());
    }
    Ok(())
}

fn validate_instance(
    root: &Path,
    capabilities: &[PreviewAdapterCapability],
    instance: &PreviewRenderedInstance,
) -> Result<()> {
    if !valid_id(&instance.instance_id)
        || instance.root_id.as_deref().is_some_and(|id| {
            !capabilities.contains(&PreviewAdapterCapability::MultipleRoots) || !valid_id(id)
        })
    {
        return Err(invalid());
    }
    validate_source(root, &instance.source)
}

fn validate_routes(root: &Path, candidates: &[PreviewRouteCandidate]) -> Result<()> {
    if candidates.len() > MAX_PREVIEW_ADAPTER_ROUTES {
        return Err(invalid());
    }
    for candidate in candidates {
        if candidate.route.is_empty()
            || candidate.route.len() > shared_types::preview::MAX_PREVIEW_ROUTE_BYTES
            || !candidate.route.starts_with('/')
            || candidate.route.starts_with("//")
            || candidate.route.contains("..")
            || candidate
                .route
                .bytes()
                .any(|byte| byte.is_ascii_control() || b"\\?#%@".contains(&byte))
        {
            return Err(invalid());
        }
        if let Some(source) = &candidate.source {
            validate_source(root, source)?;
        }
    }
    Ok(())
}

struct SnapshotRoot {
    path: PathBuf,
    device: u64,
    inode: u64,
}

pub struct PreviewAdapterState {
    root: PathBuf,
    expected_root: Option<SnapshotRoot>,
    snapshot: PreviewAdapterSnapshot,
    instances: BTreeMap<String, PreviewRenderedInstance>,
}

impl PreviewAdapterState {
    pub fn new(root: PathBuf) -> Self {
        let expected_root = root.canonicalize().ok().and_then(|path| {
            let metadata = path.metadata().ok()?;
            metadata.is_dir().then_some(SnapshotRoot {
                path,
                device: metadata.dev(),
                inode: metadata.ino(),
            })
        });
        let status = if expected_root.is_some() {
            PreviewAdapterStatus::Absent
        } else {
            PreviewAdapterStatus::Unavailable
        };
        Self { root, expected_root, snapshot: empty_snapshot(status), instances: BTreeMap::new() }
    }

    pub fn snapshot(&mut self) -> PreviewAdapterSnapshot {
        self.ensure_root();
        self.snapshot.clone()
    }

    pub fn reset(&mut self) {
        self.instances.clear();
        self.snapshot = empty_snapshot(PreviewAdapterStatus::Absent);
        self.ensure_root();
    }

    pub fn invalidate(&mut self) {
        self.reset();
        if self.snapshot.status != PreviewAdapterStatus::Unavailable {
            self.snapshot.status = PreviewAdapterStatus::Error;
        }
    }

    fn ensure_root(&mut self) -> bool {
        let valid = self.expected_root.as_ref().is_some_and(|expected| {
            self.root.canonicalize().is_ok_and(|current| {
                current.as_path() == expected.path.as_path()
                    && current.metadata().is_ok_and(|metadata| {
                        metadata.is_dir()
                            && metadata.dev() == expected.device
                            && metadata.ino() == expected.inode
                    })
            })
        });
        if !valid {
            self.instances.clear();
            self.snapshot = empty_snapshot(PreviewAdapterStatus::Unavailable);
        }
        valid
    }

    pub fn can_focus(&mut self, instance_id: &str) -> bool {
        if !self.ensure_root() {
            return false;
        }
        self.snapshot.status == PreviewAdapterStatus::Available
            && self.snapshot.capabilities.contains(&PreviewAdapterCapability::Focus)
            && self.instances.contains_key(instance_id)
    }

    fn apply_instance(&mut self, instance: PreviewRenderedInstance, reuse: bool) -> Result<()> {
        if self.snapshot.status != PreviewAdapterStatus::Available {
            return Err(invalid());
        }
        let root = self.expected_root.as_ref().ok_or_else(invalid)?;
        validate_instance(&root.path, &self.snapshot.capabilities, &instance)?;
        let mounted = self.instances.contains_key(&instance.instance_id);
        if mounted != reuse || !mounted && self.instances.len() >= MAX_PREVIEW_ADAPTER_INSTANCES {
            return Err(invalid());
        }
        self.instances.insert(instance.instance_id.clone(), instance);
        self.snapshot.instances = self.instances.values().cloned().collect();
        Ok(())
    }

    pub fn accept_raw(&mut self, raw: &str, session_id: &str, revision: &str) -> Result<()> {
        if !self.ensure_root() {
            return Err(Error::RepositoryPathUnavailable { path: self.root.clone() });
        }
        let result = self.validate_and_apply(raw, session_id, revision);
        if result.is_err() {
            self.invalidate();
        }
        result
    }

    fn validate_and_apply(&mut self, raw: &str, session_id: &str, revision: &str) -> Result<()> {
        if raw.len() > MAX_PREVIEW_ADAPTER_MESSAGE_BYTES {
            return Err(invalid());
        }
        let envelope: PreviewAdapterEnvelope = serde_json::from_str(raw).map_err(|_| invalid())?;
        if envelope.session_id != session_id || envelope.revision != revision {
            return Err(invalid());
        }
        match envelope.message {
            PreviewAdapterMessage::Handshake {
                protocol_version,
                adapter_name,
                adapter_version,
                build_mode,
                capabilities,
            } => {
                if !valid_id(&adapter_name)
                    || adapter_version.is_empty()
                    || adapter_version.len() > MAX_ADAPTER_VERSION_BYTES
                    || !adapter_version
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
                    || capabilities.len() > PREVIEW_ADAPTER_HOST_CAPABILITIES.len()
                    || capabilities
                        .iter()
                        .enumerate()
                        .any(|(index, capability)| capabilities[..index].contains(capability))
                {
                    return Err(invalid());
                }
                self.instances.clear();
                self.snapshot.instances.clear();
                self.snapshot.route_candidates.clear();
                self.snapshot.adapter_name = Some(adapter_name);
                self.snapshot.adapter_version = Some(adapter_version);
                self.snapshot.build_mode = Some(build_mode);
                self.snapshot.capabilities = capabilities;
                self.snapshot.status = if protocol_version == PREVIEW_ADAPTER_PROTOCOL_VERSION
                    && build_mode != PreviewAdapterBuildMode::ProductionNoMetadata
                    && self.snapshot.capabilities.contains(&PreviewAdapterCapability::SourceMapping)
                {
                    PreviewAdapterStatus::Available
                } else {
                    PreviewAdapterStatus::Unsupported
                };
            }
            PreviewAdapterMessage::Mounted(instance) => self.apply_instance(instance, false)?,
            PreviewAdapterMessage::Reused(instance) => self.apply_instance(instance, true)?,
            PreviewAdapterMessage::Unmounted { instance_id } => {
                if self.snapshot.status != PreviewAdapterStatus::Available
                    || !valid_id(&instance_id)
                {
                    return Err(invalid());
                }
                if self.instances.remove(&instance_id).is_none() {
                    return Err(invalid());
                }
                self.snapshot.instances = self.instances.values().cloned().collect();
            }
            PreviewAdapterMessage::Routes { candidates } => {
                if self.snapshot.status != PreviewAdapterStatus::Available
                    || !self.snapshot.capabilities.contains(&PreviewAdapterCapability::Routes)
                {
                    return Err(invalid());
                }
                let root = self.expected_root.as_ref().ok_or_else(invalid)?;
                validate_routes(&root.path, &candidates)?;
                self.snapshot.route_candidates = candidates;
            }
            PreviewAdapterMessage::Error => {
                self.reset();
                self.snapshot.status = PreviewAdapterStatus::Error;
            }
        }
        Ok(())
    }
}
