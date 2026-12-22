use std::collections::{BTreeMap, BTreeSet};
use std::io::ErrorKind;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use shared_errors::{Error, PreviewSourceUnavailableReason, Result};
use shared_types::preview::{
    MAX_PREVIEW_ADAPTER_INSTANCES, MAX_PREVIEW_ADAPTER_MESSAGE_BYTES, MAX_PREVIEW_ADAPTER_ROUTES,
    MAX_PREVIEW_ID_BYTES, PREVIEW_ADAPTER_HOST_CAPABILITIES, PREVIEW_ADAPTER_PROTOCOL_VERSION,
    PreviewAdapterBuildMode, PreviewAdapterCapability, PreviewAdapterEnvelope,
    PreviewAdapterMessage, PreviewAdapterSnapshot, PreviewAdapterStatus, PreviewRenderedInstance,
    PreviewRouteCandidate, PreviewSourceLocation, validate_preview_path,
};

const INVALID_ADAPTER_MESSAGE: &str = "invalid preview adapter message";
const MAX_ADAPTER_VERSION_BYTES: usize = 64;
const MAX_JAVASCRIPT_SAFE_INTEGER: u64 = 9_007_199_254_740_991;
pub const MAX_REACT_SOURCE_PATHS: usize = 256;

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

fn source_unavailable(path: &Path, reason: PreviewSourceUnavailableReason) -> Error {
    Error::PreviewSourceUnavailable { path: path.to_path_buf(), reason }
}

fn source_io_error(path: &Path, error: std::io::Error) -> Error {
    let reason = match error.kind() {
        ErrorKind::NotFound => PreviewSourceUnavailableReason::NotFound,
        ErrorKind::PermissionDenied => PreviewSourceUnavailableReason::PermissionDenied,
        _ => PreviewSourceUnavailableReason::Other,
    };
    source_unavailable(path, reason)
}

#[derive(Clone, PartialEq, Eq)]
struct SourceIdentity {
    path: PathBuf,
    device: u64,
    inode: u64,
    size: u64,
    modified_seconds: i64,
    modified_nanoseconds: i64,
}

fn source_identity(root: &Path, source: &PreviewSourceLocation) -> Result<SourceIdentity> {
    if !crate::preview_mapping::valid_repository_path(&source.path) {
        return Err(invalid());
    }
    if source.path == "." || source.line == 0 || source.column == 0 {
        return Err(invalid());
    }
    let requested = root.join(&source.path);
    let source_path =
        requested.canonicalize().map_err(|error| source_io_error(&requested, error))?;
    if !source_path.starts_with(root) {
        return Err(invalid());
    }
    let metadata = source_path.metadata().map_err(|error| source_io_error(&source_path, error))?;
    if !metadata.is_file() {
        return Err(source_unavailable(&source_path, PreviewSourceUnavailableReason::Other));
    }
    Ok(SourceIdentity {
        path: source_path,
        device: metadata.dev(),
        inode: metadata.ino(),
        size: metadata.len(),
        modified_seconds: metadata.mtime(),
        modified_nanoseconds: metadata.mtime_nsec(),
    })
}

fn validate_instance_shape(
    capabilities: &[PreviewAdapterCapability],
    allowed_sources: Option<&BTreeSet<String>>,
    instance: &PreviewRenderedInstance,
) -> Result<()> {
    if !valid_id(&instance.instance_id)
        || allowed_sources.is_some_and(|paths| !paths.contains(&instance.source.path))
        || instance.root_id.as_deref().is_some_and(|id| {
            !capabilities.contains(&PreviewAdapterCapability::MultipleRoots) || !valid_id(id)
        })
        || !crate::preview_mapping::valid_repository_path(&instance.source.path)
        || instance.source.path == "."
        || instance.source.line == 0
        || instance.source.column == 0
    {
        return Err(invalid());
    }
    Ok(())
}

fn validate_routes(
    root: &Path,
    candidates: &[PreviewRouteCandidate],
) -> Result<Vec<(PreviewSourceLocation, SourceIdentity)>> {
    if candidates.len() > MAX_PREVIEW_ADAPTER_ROUTES {
        return Err(invalid());
    }
    let mut sources = Vec::new();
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
            sources.push((source.clone(), source_identity(root, source)?));
        }
    }
    Ok(sources)
}

type ValidatedSourcePaths = (Vec<String>, Vec<(PreviewSourceLocation, SourceIdentity)>);

struct SnapshotRoot {
    path: PathBuf,
    device: u64,
    inode: u64,
}

pub struct PreviewAdapterState {
    root: PathBuf,
    expected_root: Option<SnapshotRoot>,
    revision_sources: Option<BTreeSet<String>>,
    snapshot: PreviewAdapterSnapshot,
    instances: BTreeMap<String, (PreviewRenderedInstance, SourceIdentity)>,
    route_sources: Vec<(PreviewSourceLocation, SourceIdentity)>,
    allowed_sources: Option<BTreeSet<String>>,
    document_sources: Vec<String>,
    document_source_identities: Vec<(PreviewSourceLocation, SourceIdentity)>,
    unavailable_source: Option<Error>,
    document_epoch: u64,
}

impl PreviewAdapterState {
    pub fn with_initial_source_paths(
        root: Option<PathBuf>,
        paths: &[String],
    ) -> Result<(Self, Vec<String>)> {
        let mut state = match root {
            Some(root) => Self::new(root),
            None => Self::unavailable(),
        };
        let (sources, _) = state.source_paths(paths)?;
        Ok((state, sources))
    }

    pub fn source_paths(&mut self, paths: &[String]) -> Result<(Vec<String>, bool)> {
        let result = self.validate_source_paths(paths);
        match result {
            Ok((sources, identities)) => {
                let allowed_sources = sources.iter().cloned().collect();
                let refresh = self.allowed_sources.as_ref() != Some(&allowed_sources)
                    || self.document_source_identities != identities
                    || matches!(
                        self.snapshot.status,
                        PreviewAdapterStatus::Absent
                            | PreviewAdapterStatus::Unavailable
                            | PreviewAdapterStatus::Error
                    );
                self.document_sources = sources.clone();
                self.document_source_identities = identities;
                if refresh {
                    self.allowed_sources = Some(allowed_sources);
                    self.reset();
                }
                Ok((sources, refresh))
            }
            Err(error) => {
                self.allowed_sources = None;
                self.document_sources.clear();
                self.document_source_identities.clear();
                self.reset();
                self.snapshot.status = PreviewAdapterStatus::Unavailable;
                self.unavailable_source = Some(error.clone());
                Err(error)
            }
        }
    }

    fn validate_source_paths(&mut self, paths: &[String]) -> Result<ValidatedSourcePaths> {
        if !self.ensure_root() {
            return Err(self.unavailable_source.as_ref().ok_or_else(invalid)?.clone());
        }
        if paths.len() > MAX_REACT_SOURCE_PATHS {
            return Err(invalid());
        }
        let root = &self.expected_root.as_ref().ok_or_else(invalid)?.path;
        let mut sources = Vec::new();
        let mut identities = Vec::new();
        for path in paths {
            validate_preview_path(path).map_err(|_| invalid())?;
            if path == "." {
                return Err(invalid());
            }
            let source = PreviewSourceLocation {
                path: path.clone(),
                line: 1,
                column: 1,
                evidence: shared_types::preview::PreviewMappingEvidence::RuntimeComponent,
            };
            let identity = source_identity(root, &source)?;
            if !sources.contains(path) {
                sources.push(path.clone());
                identities.push((source, identity));
            }
        }
        identities.sort_by(|left, right| left.0.path.cmp(&right.0.path));
        Ok((sources, identities))
    }

    pub fn unavailable() -> Self {
        Self {
            root: PathBuf::new(),
            expected_root: None,
            revision_sources: None,
            snapshot: empty_snapshot(PreviewAdapterStatus::Unavailable),
            instances: BTreeMap::new(),
            route_sources: Vec::new(),
            allowed_sources: None,
            document_sources: Vec::new(),
            document_source_identities: Vec::new(),
            unavailable_source: None,
            document_epoch: 0,
        }
    }

    pub fn new(root: PathBuf) -> Self {
        Self::with_revision_sources(root, None)
    }

    pub fn for_revision(root: PathBuf, sources: Vec<String>) -> Self {
        Self::with_revision_sources(root, Some(sources.into_iter().collect()))
    }

    fn with_revision_sources(root: PathBuf, revision_sources: Option<BTreeSet<String>>) -> Self {
        let resolved = (|| {
            let path = root.canonicalize().map_err(|error| source_io_error(&root, error))?;
            let metadata = path.metadata().map_err(|error| source_io_error(&path, error))?;
            if !metadata.is_dir() {
                return Err(source_unavailable(&path, PreviewSourceUnavailableReason::Other));
            }
            Ok(SnapshotRoot { path, device: metadata.dev(), inode: metadata.ino() })
        })();
        let (expected_root, unavailable_source) = match resolved {
            Ok(root) => (Some(root), None),
            Err(error) => (None, Some(error)),
        };
        let status = if expected_root.is_some() {
            PreviewAdapterStatus::Absent
        } else {
            PreviewAdapterStatus::Unavailable
        };
        Self {
            root,
            expected_root,
            revision_sources,
            snapshot: empty_snapshot(status),
            instances: BTreeMap::new(),
            route_sources: Vec::new(),
            allowed_sources: None,
            document_sources: Vec::new(),
            document_source_identities: Vec::new(),
            unavailable_source,
            document_epoch: 0,
        }
    }

    pub fn snapshot(&mut self) -> Result<PreviewAdapterSnapshot> {
        if !self.ensure_root() {
            return Err(self.unavailable_source.as_ref().ok_or_else(invalid)?.clone());
        }
        self.ensure_sources()?;
        if let Some(error) = &self.unavailable_source {
            return Err(error.clone());
        }
        Ok(self.snapshot.clone())
    }

    pub fn document_epoch(&self) -> u64 {
        self.document_epoch
    }

    pub fn document_source_paths(&self) -> &[String] {
        &self.document_sources
    }

    pub fn advance_document(&mut self) -> Result<u64> {
        let next = self.document_epoch.checked_add(1).ok_or_else(invalid)?;
        if next > MAX_JAVASCRIPT_SAFE_INTEGER {
            self.invalidate();
            return Err(invalid());
        }
        self.document_epoch = next;
        self.reset_document();
        Ok(self.document_epoch)
    }

    pub fn reset(&mut self) {
        self.unavailable_source = None;
        self.reset_document();
    }

    fn reset_document(&mut self) {
        self.instances.clear();
        self.route_sources.clear();
        self.snapshot = empty_snapshot(PreviewAdapterStatus::Absent);
        self.ensure_root();
        if self.unavailable_source.is_some() {
            self.snapshot.status = PreviewAdapterStatus::Unavailable;
        }
    }

    pub fn invalidate(&mut self) {
        self.reset_document();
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
            self.route_sources.clear();
            self.document_sources.clear();
            self.document_source_identities.clear();
            if self.unavailable_source.is_none() {
                self.unavailable_source =
                    Some(Error::RepositoryPathUnavailable { path: self.root.clone() });
            }
            self.snapshot = empty_snapshot(PreviewAdapterStatus::Unavailable);
        }
        valid
    }

    fn ensure_sources(&mut self) -> Result<()> {
        let root = self.expected_root.as_ref().ok_or_else(invalid)?;
        let stale = self
            .document_source_identities
            .iter()
            .map(|(source, identity)| (source, identity))
            .chain(self.instances.values().map(|(instance, identity)| (&instance.source, identity)))
            .chain(self.route_sources.iter().map(|(source, identity)| (source, identity)))
            .find_map(|(source, expected)| match source_identity(&root.path, source) {
                Ok(current) if current == *expected => None,
                Err(error) => Some(error),
                Ok(_) => {
                    Some(Error::RepositoryPathUnavailable { path: root.path.join(&source.path) })
                }
            });
        if let Some(error) = stale {
            self.instances.clear();
            self.route_sources.clear();
            self.document_sources.clear();
            self.document_source_identities.clear();
            self.snapshot = empty_snapshot(PreviewAdapterStatus::Unavailable);
            self.unavailable_source = Some(error.clone());
            return Err(error);
        }
        Ok(())
    }

    pub fn can_focus(&mut self, instance_id: &str) -> Result<()> {
        if !self.ensure_root() {
            return Err(self.unavailable_source.as_ref().ok_or_else(invalid)?.clone());
        }
        self.ensure_sources()?;
        if let Some(error) = &self.unavailable_source {
            return Err(error.clone());
        }
        if self.snapshot.status == PreviewAdapterStatus::Available
            && self.snapshot.capabilities.contains(&PreviewAdapterCapability::Focus)
            && self.instances.contains_key(instance_id)
        {
            Ok(())
        } else {
            Err(invalid())
        }
    }

    fn apply_instance(&mut self, instance: PreviewRenderedInstance, reuse: bool) -> Result<()> {
        if self.snapshot.status != PreviewAdapterStatus::Available {
            return Err(invalid());
        }
        let root = self.expected_root.as_ref().ok_or_else(invalid)?;
        let allowed_sources = if self.snapshot.adapter_name.as_deref() == Some("vue") {
            None
        } else {
            self.allowed_sources.as_ref()
        };
        validate_instance_shape(&self.snapshot.capabilities, allowed_sources, &instance)?;
        if self
            .revision_sources
            .as_ref()
            .is_some_and(|sources| !sources.contains(&instance.source.path))
        {
            self.instances.remove(&instance.instance_id);
            self.snapshot.instances =
                self.instances.values().map(|(instance, _)| instance.clone()).collect();
            return Ok(());
        }
        let identity = source_identity(&root.path, &instance.source)?;
        let mounted = self.instances.contains_key(&instance.instance_id);
        if mounted != reuse || !mounted && self.instances.len() >= MAX_PREVIEW_ADAPTER_INSTANCES {
            return Err(invalid());
        }
        self.instances.insert(instance.instance_id.clone(), (instance, identity));
        self.snapshot.instances =
            self.instances.values().map(|(instance, _)| instance.clone()).collect();
        Ok(())
    }

    pub fn accept_raw(&mut self, raw: &str, session_id: &str, revision: &str) -> Result<()> {
        if !self.ensure_root() {
            return Err(self.unavailable_source.as_ref().ok_or_else(invalid)?.clone());
        }
        if let Some(error) = &self.unavailable_source {
            return Err(error.clone());
        }
        let envelope = if raw.len() > MAX_PREVIEW_ADAPTER_MESSAGE_BYTES {
            Err(invalid())
        } else {
            serde_json::from_str::<PreviewAdapterEnvelope>(raw).map_err(|_| invalid())
        };
        let envelope = match envelope {
            Ok(envelope) => envelope,
            Err(error) => {
                self.invalidate();
                return Err(error);
            }
        };
        if envelope.session_id != session_id || envelope.revision != revision {
            return Err(invalid());
        }
        if envelope.document_epoch != self.document_epoch {
            return Ok(());
        }
        let result = self.validate_and_apply(envelope.message);
        match &result {
            Err(error)
                if error.is_repository_unavailable()
                    || matches!(error, Error::PreviewSourceUnavailable { .. }) =>
            {
                self.instances.clear();
                self.route_sources.clear();
                self.document_sources.clear();
                self.document_source_identities.clear();
                self.snapshot = empty_snapshot(PreviewAdapterStatus::Unavailable);
                self.unavailable_source = Some(error.clone());
            }
            Err(_) => self.invalidate(),
            Ok(()) => {}
        }
        result
    }

    fn validate_and_apply(&mut self, message: PreviewAdapterMessage) -> Result<()> {
        match message {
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
                self.route_sources.clear();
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
                self.instances.remove(&instance_id);
                self.snapshot.instances =
                    self.instances.values().map(|(instance, _)| instance.clone()).collect();
            }
            PreviewAdapterMessage::Routes { candidates } => {
                if self.snapshot.status != PreviewAdapterStatus::Available
                    || !self.snapshot.capabilities.contains(&PreviewAdapterCapability::Routes)
                {
                    return Err(invalid());
                }
                let root = self.expected_root.as_ref().ok_or_else(invalid)?;
                self.route_sources = validate_routes(&root.path, &candidates)?;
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
