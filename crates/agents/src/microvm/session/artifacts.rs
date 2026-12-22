use super::*;

#[derive(Clone, Copy)]
pub struct ResourceLimits {
    pub(super) vcpus: u8,
    pub(super) memory_bytes: u64,
    pub(super) scratch_bytes: u64,
    pub(super) output_bytes: u64,
    pub(super) runtime: Duration,
}

impl ResourceLimits {
    pub fn vcpus(&self) -> u8 {
        self.vcpus
    }

    pub fn memory_bytes(&self) -> u64 {
        self.memory_bytes
    }

    pub fn scratch_bytes(&self) -> u64 {
        self.scratch_bytes
    }

    pub fn runtime(&self) -> Duration {
        self.runtime
    }

    pub fn new(
        vcpus: u8,
        memory_bytes: u64,
        scratch_bytes: u64,
        output_bytes: u64,
        runtime: Duration,
    ) -> Result<Self> {
        if !(MIN_VCPUS..=MAX_VCPUS).contains(&vcpus)
            || !(MIN_MEMORY_BYTES..=MAX_MEMORY_BYTES).contains(&memory_bytes)
            || !(MIN_LIMIT..=MAX_SCRATCH_BYTES).contains(&scratch_bytes)
            || !(MIN_LIMIT..=MAX_OUTPUT_BYTES).contains(&output_bytes)
            || runtime.is_zero()
            || runtime > MAX_RUNTIME
        {
            return Err(refused(MicroVmStage::Preflight, MicroVmRefusal::DiskLimit));
        }
        Ok(Self { vcpus, memory_bytes, scratch_bytes, output_bytes, runtime })
    }
}

pub fn cli_ack_timeout(
    bundle: Option<&crate::conflict_delivery::ConflictBundleFile>,
    runtime: Duration,
) -> Result<Duration> {
    let transfer = match bundle {
        Some(bundle) => {
            let bytes = u64::try_from(bundle.bytes).map_err(|_| {
                refused(MicroVmStage::Preflight, MicroVmRefusal::InvalidGuestProtocol)
            })?;
            Duration::from_secs(
                bytes.div_ceil(crate::conflict_delivery::BUNDLE_SNAPSHOT_BYTES_PER_SECOND),
            )
        }
        None => Duration::ZERO,
    };
    let timeout = CLI_ACK_DEADLINE
        .checked_add(transfer)
        .ok_or_else(|| refused(MicroVmStage::Preflight, MicroVmRefusal::InvalidGuestProtocol))?;
    Ok(timeout.min(runtime))
}

#[derive(Clone)]
pub struct SessionArtifacts {
    pub(super) manifest: PathBuf,
    pub(super) manifest_bytes: u64,
    pub(super) kernel: PathBuf,
    pub(super) kernel_sha256: [u8; SHA256_BYTES],
    pub(super) kernel_bytes: u64,
    pub(super) base_disk: PathBuf,
    pub(super) base_disk_sha256: [u8; SHA256_BYTES],
    pub(super) base_disk_bytes: u64,
    pub(super) sidecar_directory: Option<PathBuf>,
    pub(super) sidecar_digest: Option<String>,
    #[cfg(target_os = "linux")]
    pub(super) sidecar_owner_policy: crate::microvm::linux::SidecarOwnerPolicy,
    pub(super) runtime_directory: PathBuf,
    pub(super) layers: Vec<GuestLayerDisk>,
    pub(super) user_layer: Option<UserLayerAttachment>,
    pub(super) antigravity: Option<AntigravityDisks>,
    pub(super) _base_view_lease: Option<Arc<dyn std::any::Any + Send + Sync>>,
    pub(super) _artifact_leases: Vec<Arc<dyn std::any::Any + Send + Sync>>,
}

pub(super) type BaseViewLease = Arc<dyn std::any::Any + Send + Sync>;

pub(super) static HELD_BASE_VIEW_LEASES: OnceLock<Mutex<BTreeMap<String, BaseViewLease>>> =
    OnceLock::new();

pub(in crate::microvm) fn retain_base_view_lease(
    id: &MicroVmSessionId,
    lease: Option<BaseViewLease>,
) {
    if let Some(lease) = lease {
        let leases = HELD_BASE_VIEW_LEASES.get_or_init(|| Mutex::new(BTreeMap::new()));
        let mut leases = match leases.lock() {
            Ok(leases) => leases,
            Err(poisoned) => poisoned.into_inner(),
        };
        leases.insert(id.as_str().to_owned(), lease);
    }
}

pub(in crate::microvm) fn release_base_view_lease(id: &MicroVmSessionId) {
    if let Some(leases) = HELD_BASE_VIEW_LEASES.get() {
        let mut leases = match leases.lock() {
            Ok(leases) => leases,
            Err(poisoned) => poisoned.into_inner(),
        };
        leases.remove(id.as_str());
    }
}

#[cfg(target_os = "linux")]
pub(in crate::microvm) fn base_view_lease_held(id: &MicroVmSessionId) -> bool {
    let Some(leases) = HELD_BASE_VIEW_LEASES.get() else {
        return false;
    };
    let leases = match leases.lock() {
        Ok(leases) => leases,
        Err(poisoned) => poisoned.into_inner(),
    };
    leases.contains_key(id.as_str())
}

pub(super) const USER_LAYER_DISK_NAME: &str = "user";

pub struct SessionArtifactFiles {
    pub manifest: PathBuf,
    pub manifest_bytes: u64,
    pub kernel: PathBuf,
    pub kernel_sha256: [u8; SHA256_BYTES],
    pub kernel_bytes: u64,
    pub base_disk: PathBuf,
    pub base_disk_sha256: [u8; SHA256_BYTES],
    pub base_disk_bytes: u64,
}

pub struct DevicePlanRequest<'a> {
    pub session_id: MicroVmSessionId,
    pub architecture: shared_types::microvm::GuestArchitecture,
    pub scratch_disk: PathBuf,
    pub share: PathBuf,
    pub resources: GuestResources,
    pub held_share: Option<&'a std::fs::File>,
    pub restored_source: Option<&'a std::fs::File>,
    pub fresh_scratch: Option<&'a ScratchLayer>,
    pub read_only_share: bool,
}

impl SessionArtifacts {
    #[cfg(all(target_os = "linux", feature = "test-support"))]
    pub fn with_trusted_sidecar_owner_for_test(
        mut self,
        owner_policy: crate::microvm::linux::SidecarOwnerPolicy,
    ) -> Self {
        self.sidecar_owner_policy = owner_policy;
        self
    }

    pub fn with_user_layer(mut self, user_layer: Option<UserLayerAttachment>) -> Self {
        self.user_layer = user_layer;
        self
    }

    pub fn with_layers(mut self, layers: Vec<GuestLayerDisk>) -> Self {
        self.layers = layers;
        self.user_layer = None;
        self
    }

    pub fn with_antigravity(mut self, launcher: GuestLayerDisk, disks: AntigravityDisks) -> Self {
        self.layers = vec![launcher];
        self.user_layer = None;
        self.antigravity = Some(disks);
        self
    }

    pub fn with_base_view_lease(mut self, lease: Arc<dyn std::any::Any + Send + Sync>) -> Self {
        self._base_view_lease = Some(lease);
        self
    }

    pub fn release_base_view_lease(&mut self) {
        self._base_view_lease = None;
    }

    pub(super) fn base_view_lease(&self) -> Option<BaseViewLease> {
        self._base_view_lease.clone()
    }

    pub fn with_artifact_lease(mut self, lease: Arc<dyn std::any::Any + Send + Sync>) -> Self {
        self._artifact_leases.push(lease);
        self
    }

    pub(crate) fn preview_base_image(&self) -> BaseImage {
        BaseImage::new(self.base_disk.clone(), self.base_disk_sha256)
    }

    pub(super) fn guest_artifacts(&self, scratch_disk: PathBuf) -> GuestArtifacts {
        GuestArtifacts {
            kernel: self.kernel.clone(),
            kernel_sha256: self.kernel_sha256,
            kernel_bytes: self.kernel_bytes,
            base_disk: self.base_disk.clone(),
            base_disk_sha256: self.base_disk_sha256,
            base_disk_bytes: self.base_disk_bytes,
            scratch_disk,
        }
    }

    pub fn fresh_device_plan<'a>(
        &self,
        mut request: DevicePlanRequest<'a>,
        scratch: &'a ScratchLayer,
    ) -> Result<DevicePlan> {
        if request.restored_source.is_some() {
            return Err(failed(MicroVmStage::Preflight, &request.session_id));
        }
        request.fresh_scratch = Some(scratch);
        self.device_plan(request)
    }

    pub fn device_plan(&self, request: DevicePlanRequest<'_>) -> Result<DevicePlan> {
        let DevicePlanRequest {
            session_id,
            architecture,
            scratch_disk,
            share,
            resources,
            held_share,
            restored_source,
            fresh_scratch,
            read_only_share,
        } = request;
        let mut spec = BackendSpec::new(
            session_id,
            architecture,
            self.guest_artifacts(scratch_disk),
            share,
            resources,
        )?
        .with_layers(
            self.layers
                .iter()
                .chain(self.antigravity.as_ref().map(|disks| &disks.program))
                .cloned()
                .collect(),
        )?
        .with_account_disk(self.antigravity.as_ref().map(|disks| disks.account.clone()))?;
        if read_only_share {
            spec = spec.read_only_share();
        }
        match (held_share, restored_source) {
            (Some(share), Some(source)) => {
                DevicePlan::from_spec_with_restored_source(&spec, share, source)
            }
            (Some(share), None) => match fresh_scratch {
                Some(scratch) => DevicePlan::from_spec_with_fresh_scratch(&spec, share, scratch),
                None => DevicePlan::from_spec_with_share(&spec, share),
            },
            (None, None) => DevicePlan::from_spec(&spec),
            (None, Some(_)) => Err(failed(MicroVmStage::Preflight, spec.session_id())),
        }
    }

    pub(crate) fn image_digest(&self) -> [u8; SHA256_BYTES] {
        self.base_disk_sha256
    }

    #[cfg(target_os = "linux")]
    pub fn sidecar_directory(&self) -> Option<&Path> {
        self.sidecar_directory.as_deref()
    }

    #[cfg(target_os = "linux")]
    pub fn runtime_directory(&self) -> &Path {
        &self.runtime_directory
    }

    pub fn new(
        files: SessionArtifactFiles,
        sidecar: Option<(PathBuf, String)>,
        runtime_directory: PathBuf,
    ) -> Result<Self> {
        let SessionArtifactFiles {
            manifest,
            manifest_bytes,
            kernel,
            kernel_sha256,
            kernel_bytes,
            base_disk,
            base_disk_sha256,
            base_disk_bytes,
        } = files;
        let (sidecar_directory, sidecar_digest) = match sidecar {
            Some((path, digest)) => (Some(path), Some(digest)),
            None => (None, None),
        };
        if !manifest.is_absolute()
            || !(1..=MAX_MANIFEST_BYTES).contains(&manifest_bytes)
            || !(1..=MAX_KERNEL_BYTES).contains(&kernel_bytes)
            || !(1..=MAX_BASE_BYTES).contains(&base_disk_bytes)
            || !kernel.is_absolute()
            || !base_disk.is_absolute()
            || !runtime_directory.is_absolute()
            || sidecar_directory.as_ref().is_some_and(|path| !path.is_absolute())
            || sidecar_digest.as_ref().is_some_and(|digest| {
                digest.len() != crate::microvm::protocol::MANIFEST_DIGEST_HEX_BYTES
                    || !digest
                        .bytes()
                        .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
            })
        {
            return Err(refused(MicroVmStage::Artifact, MicroVmRefusal::InvalidGuestDigest));
        }
        Ok(Self {
            manifest,
            manifest_bytes,
            kernel,
            kernel_sha256,
            kernel_bytes,
            base_disk,
            base_disk_sha256,
            base_disk_bytes,
            sidecar_directory,
            sidecar_digest,
            #[cfg(target_os = "linux")]
            sidecar_owner_policy: crate::microvm::linux::SidecarOwnerPolicy::root(),
            runtime_directory,
            layers: Vec::new(),
            user_layer: None,
            antigravity: None,
            _base_view_lease: None,
            _artifact_leases: Vec::new(),
        })
    }

    pub fn verify(
        &self,
        architecture: shared_types::microvm::GuestArchitecture,
        manifest_digest: &str,
    ) -> Result<()> {
        if let Some(attachment) = &self.user_layer {
            attachment
                .validate()
                .map_err(|_| refused(MicroVmStage::Artifact, MicroVmRefusal::InvalidGuestDigest))?;
            let disk =
                self.layers.iter().find(|layer| layer.name == USER_LAYER_DISK_NAME).ok_or_else(
                    || refused(MicroVmStage::Artifact, MicroVmRefusal::InvalidGuestDigest),
                )?;
            let digest = disk.sha256.iter().map(|byte| format!("{byte:02x}")).collect::<String>();
            if digest != attachment.sha256 {
                return Err(refused(MicroVmStage::Artifact, MicroVmRefusal::InvalidGuestDigest));
            }
        }
        verify_session_artifacts(self, architecture, manifest_digest)
    }
}

#[derive(Clone)]
pub struct SelectedCliProfile {
    pub(super) cli: String,
    pub(super) payload: Vec<u8>,
    pub(super) antigravity: Option<AntigravityDisks>,
}

impl SelectedCliProfile {
    pub fn with_account_disk(disks: AntigravityDisks) -> Self {
        Self { cli: ANTIGRAVITY_CLI.to_owned(), payload: Vec::new(), antigravity: Some(disks) }
    }

    pub fn new(cli: String, mut payload: Vec<u8>) -> Result<Self> {
        if cli.is_empty()
            || cli.len() > MAX_CLI_ID_BYTES
            || !cli
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
            || payload.is_empty()
            || payload.len()
                > FrameLimits::default().max_payload_bytes()
                    - CONTROL_PROFILE_INSTALL.len()
                    - MAX_CLI_ID_BYTES
                    - 1
        {
            payload.fill(0);
            return Err(refused(MicroVmStage::Preflight, MicroVmRefusal::InvalidGuestProtocol));
        }
        Ok(Self { cli, payload, antigravity: None })
    }

    pub fn cli(&self) -> &str {
        &self.cli
    }

    pub fn payload(&self) -> &[u8] {
        &self.payload
    }

    pub(super) fn install_payload(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(
            CONTROL_PROFILE_INSTALL.len() + 1 + self.cli.len() + self.payload.len(),
        );
        bytes.extend_from_slice(CONTROL_PROFILE_INSTALL);
        bytes.push(self.cli.len() as u8);
        bytes.extend_from_slice(self.cli.as_bytes());
        bytes.extend_from_slice(&self.payload);
        bytes
    }
}

impl Drop for SelectedCliProfile {
    fn drop(&mut self) {
        self.payload.fill(0);
        std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
        std::hint::black_box(&self.payload);
    }
}
