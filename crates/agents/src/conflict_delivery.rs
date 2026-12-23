use crate::GuestCommandSpec;
use crate::host_relay::private_directory;
use crate::microvm::protocol::{HOST_NONCE_BYTES, SHARE_MOUNT_POINT};
use crate::microvm::share::WorktreeShare;
use base64::display::Base64Display;
use base64::engine::general_purpose::STANDARD;
use rustix::fs::RawMode;
use serde::{Deserialize, Serialize, Serializer};
use sha2::{Digest, Sha256};
use shared_errors::{
    AgentToolingRejection, ConflictAgentRefusal, Error, MicroVmRefusal, MicroVmStage, Result,
};
use shared_types::agent_runtime::AgentRunInput;
use shared_types::{
    ConflictAgentBundle, ConflictAgentNodeIdentity, ConflictAgentPath, ConflictAgentStages,
    ConflictBlob,
};
use std::io::{self, BufWriter, Write};
use std::os::unix::fs::OpenOptionsExt;

pub const STAGED_CONFLICT_BUNDLE_FILE_PREFIX: &str = ".gitvane-conflict-bundle-";
pub const STAGED_CONFLICT_BUNDLE_PATH_ENV: &str = "GITVANE_CONFLICT_BUNDLE_PATH";
const STAGED_CONFLICT_BUNDLE_FILE_SUFFIX: &str = ".json";
const STAGED_CONFLICT_BUNDLE_MODE: RawMode = 0o444;
const HOST_CONFLICT_BUNDLE_MODE: u32 = 0o400;
const STAGE_WRITE_BUFFER_BYTES: usize = 64 * 1024;
const SHA256_HEX_BYTES: usize = 64;
const SNAPSHOT_FILESYSTEM_HEADROOM_DIVISOR: u64 = 8;
const SNAPSHOT_FILESYSTEM_BLOCK_BYTES: u64 = 4096;
pub const BUNDLE_SNAPSHOT_BYTES_PER_SECOND: u64 = 1024 * 1024;

pub fn conflict_bundle_scratch_bytes(scratch_bytes: u64, bundle_bytes: usize) -> Result<u64> {
    let invalid = || Error::MicroVmRefused {
        stage: MicroVmStage::Preflight,
        reason: MicroVmRefusal::DiskLimit,
    };
    let bundle_bytes = u64::try_from(bundle_bytes).map_err(|_| invalid())?;
    let payload = scratch_bytes.checked_add(bundle_bytes).ok_or_else(invalid)?;
    let capacity = payload
        .checked_add(payload.div_ceil(SNAPSHOT_FILESYSTEM_HEADROOM_DIVISOR))
        .ok_or_else(invalid)?;
    capacity
        .div_ceil(SNAPSHOT_FILESYSTEM_BLOCK_BYTES)
        .checked_mul(SNAPSHOT_FILESYSTEM_BLOCK_BYTES)
        .ok_or_else(invalid)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConflictBundleFile {
    pub path: String,
    pub sha256: String,
    pub bytes: usize,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StdinReference {
    conflict_bundle_file: Option<ConflictBundleFile>,
}

struct Base64Content<'a>(&'a [u8]);

impl Serialize for Base64Content<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        serializer.collect_str(&Base64Display::new(self.0, &STANDARD))
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct GuestBlob<'a> {
    oid: &'a str,
    mode: u32,
    content: Base64Content<'a>,
}

impl<'a> From<&'a ConflictBlob> for GuestBlob<'a> {
    fn from(blob: &'a ConflictBlob) -> Self {
        Self { oid: &blob.oid, mode: blob.mode, content: Base64Content(&blob.content) }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct GuestStages<'a> {
    ancestor: Option<GuestBlob<'a>>,
    ours: Option<GuestBlob<'a>>,
    theirs: Option<GuestBlob<'a>>,
}

impl<'a> From<&'a ConflictAgentStages> for GuestStages<'a> {
    fn from(stages: &'a ConflictAgentStages) -> Self {
        Self {
            ancestor: stages.ancestor.as_ref().map(GuestBlob::from),
            ours: stages.ours.as_ref().map(GuestBlob::from),
            theirs: stages.theirs.as_ref().map(GuestBlob::from),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct GuestPath<'a> {
    path: &'a str,
    stages: GuestStages<'a>,
}

impl<'a> From<&'a ConflictAgentPath> for GuestPath<'a> {
    fn from(entry: &'a ConflictAgentPath) -> Self {
        Self { path: &entry.path, stages: GuestStages::from(&entry.stages) }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct GuestBundle<'a> {
    node: &'a ConflictAgentNodeIdentity,
    paths: Vec<GuestPath<'a>>,
}

impl<'a> From<&'a ConflictAgentBundle> for GuestBundle<'a> {
    fn from(bundle: &'a ConflictAgentBundle) -> Self {
        Self { node: bundle.node(), paths: bundle.paths().iter().map(GuestPath::from).collect() }
    }
}

struct DigestWriter<W: Write> {
    inner: W,
    digest: Sha256,
    bytes: usize,
}

impl<W: Write> DigestWriter<W> {
    fn new(inner: W) -> Self {
        Self { inner, digest: Sha256::new(), bytes: 0 }
    }

    fn finish(mut self) -> io::Result<(String, usize)> {
        self.inner.flush()?;
        Ok((format!("{:x}", self.digest.finalize()), self.bytes))
    }
}

impl<W: Write> Write for DigestWriter<W> {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        let written = self.inner.write(buffer)?;
        self.digest.update(&buffer[..written]);
        self.bytes = self.bytes.saturating_add(written);
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

fn protocol_rejected() -> Error {
    Error::AgentTooling { reason: AgentToolingRejection::ProtocolRejected }
}

fn matches_descriptor(descriptor: &ConflictBundleFile, sha256: String, bytes: usize) -> Result<()> {
    if sha256 == descriptor.sha256 && bytes == descriptor.bytes {
        return Ok(());
    }
    Err(staged_bundle_mismatch(descriptor, sha256, bytes))
}

fn staged_bundle_mismatch(descriptor: &ConflictBundleFile, sha256: String, bytes: usize) -> Error {
    Error::ConflictAgentRefused {
        reason: ConflictAgentRefusal::StagedBundleMismatch {
            path: descriptor.path.clone(),
            expected_sha256: descriptor.sha256.clone(),
            actual_sha256: sha256,
            expected_bytes: descriptor.bytes,
            actual_bytes: bytes,
        },
    }
}

fn discard_staged_on_error(share: &mut WorktreeShare, outcome: Result<()>) -> Result<()> {
    outcome.map_err(|error| match share.remove_staged_files() {
        Ok(()) => error,
        Err(cleanup) => error.with_cleanup(cleanup),
    })
}

fn serialize_guest_bundle<W: Write>(bundle: &ConflictAgentBundle, writer: W) -> io::Result<()> {
    serde_json::to_writer(writer, &GuestBundle::from(bundle)).map_err(io::Error::other)
}

fn guest_path() -> Result<String> {
    let mut nonce = [0_u8; HOST_NONCE_BYTES];
    getrandom::fill(&mut nonce).map_err(|_| protocol_rejected())?;
    let suffix: String = nonce.iter().map(|byte| format!("{byte:02x}")).collect();
    Ok(format!(
        "{SHARE_MOUNT_POINT}/{STAGED_CONFLICT_BUNDLE_FILE_PREFIX}{suffix}{STAGED_CONFLICT_BUNDLE_FILE_SUFFIX}"
    ))
}

fn staged_name(descriptor: &ConflictBundleFile) -> Result<&str> {
    let name = descriptor
        .path
        .strip_prefix(SHARE_MOUNT_POINT)
        .and_then(|path| path.strip_prefix('/'))
        .ok_or_else(protocol_rejected)?;
    name.strip_prefix(STAGED_CONFLICT_BUNDLE_FILE_PREFIX)
        .and_then(|path| path.strip_suffix(STAGED_CONFLICT_BUNDLE_FILE_SUFFIX))
        .filter(|nonce| {
            nonce.len() == HOST_NONCE_BYTES * 2
                && nonce.bytes().all(|byte| byte.is_ascii_hexdigit())
        })
        .map(|_| name)
        .ok_or_else(protocol_rejected)
}

pub fn describe_conflict_bundle(bundle: &ConflictAgentBundle) -> Result<ConflictBundleFile> {
    let (sha256, bytes) = bundle_digest(bundle)?;
    Ok(ConflictBundleFile { path: guest_path()?, sha256, bytes })
}

fn bundle_digest(bundle: &ConflictAgentBundle) -> Result<(String, usize)> {
    let mut digest = DigestWriter::new(io::sink());
    serialize_guest_bundle(bundle, &mut digest).map_err(|_| protocol_rejected())?;
    digest.finish().map_err(|_| protocol_rejected())
}

pub fn guest_stdin_bytes(input: &AgentRunInput) -> Result<Vec<u8>> {
    let reference = input.conflict_bundle().map(describe_conflict_bundle).transpose()?;
    serde_json::to_vec(&input.guest_view(reference.as_ref())).map_err(|_| protocol_rejected())
}

pub fn launch_descriptor(
    input: &AgentRunInput,
    stdin: &[u8],
) -> Result<Option<ConflictBundleFile>> {
    let descriptor = serde_json::from_slice::<StdinReference>(stdin)
        .map_err(|_| protocol_rejected())?
        .conflict_bundle_file;
    let descriptor = match (input.conflict_bundle(), descriptor) {
        (None, None) => return Ok(None),
        (Some(_), Some(descriptor)) => descriptor,
        _ => return Err(protocol_rejected()),
    };
    staged_name(&descriptor)?;
    if descriptor.sha256.len() != SHA256_HEX_BYTES
        || !descriptor.sha256.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Err(protocol_rejected());
    }
    Ok(Some(descriptor))
}

pub fn stage_conflict_bundle(
    share: &mut WorktreeShare,
    bundle: &ConflictAgentBundle,
    expected: &ConflictBundleFile,
) -> Result<()> {
    let name = staged_name(expected)?;
    let (sha256, bytes) = bundle_digest(bundle)?;
    matches_descriptor(expected, sha256, bytes)?;
    if share.has_staged_file(name) {
        return read_staged_conflict_bundle(share, expected);
    }
    share.stage_file(name, STAGED_CONFLICT_BUNDLE_MODE, &expected.sha256, expected.bytes, |file| {
        let mut writer = BufWriter::with_capacity(STAGE_WRITE_BUFFER_BYTES, file);
        serialize_guest_bundle(bundle, &mut writer)?;
        writer.flush()
    })
}

pub fn read_staged_conflict_bundle(
    share: &WorktreeShare,
    descriptor: &ConflictBundleFile,
) -> Result<()> {
    let Some((sha256, bytes)) = share.staged_file_digest(staged_name(descriptor)?)? else {
        return Err(staged_bundle_mismatch(descriptor, format!("{:x}", Sha256::digest(b"")), 0));
    };
    matches_descriptor(descriptor, sha256, bytes)
}

pub fn stage_for_launch(
    share: &mut WorktreeShare,
    input: &AgentRunInput,
    stdin: &[u8],
) -> Result<()> {
    let Some(bundle) = input.conflict_bundle() else {
        return Ok(());
    };
    let descriptor = launch_descriptor(input, stdin)?.ok_or_else(protocol_rejected)?;
    let staged = stage_conflict_bundle(share, bundle, &descriptor);
    discard_staged_on_error(share, staged)
}

pub(crate) fn place_host_conflict_bundle(
    spec: &mut GuestCommandSpec,
) -> Result<Option<tempfile::TempDir>> {
    let Some(bundle) = spec.input.conflict_bundle() else {
        return Ok(None);
    };
    let mut descriptor =
        launch_descriptor(&spec.input, &spec.stdin)?.ok_or_else(protocol_rejected)?;
    let directory = private_directory()?;
    let path = directory.path().join(staged_name(&descriptor)?);
    let host_path = path.to_str().ok_or_else(protocol_rejected)?;
    let file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(HOST_CONFLICT_BUNDLE_MODE)
        .open(&path)
        .map_err(|_| protocol_rejected())?;
    let mut writer = DigestWriter::new(BufWriter::with_capacity(STAGE_WRITE_BUFFER_BYTES, file));
    serialize_guest_bundle(bundle, &mut writer).map_err(|_| protocol_rejected())?;
    let (sha256, bytes) = writer.finish().map_err(|_| protocol_rejected())?;
    matches_descriptor(&descriptor, sha256, bytes)?;
    let guest_path = std::mem::replace(&mut descriptor.path, host_path.to_owned());
    let quoted = serde_json::to_string(host_path).map_err(|_| protocol_rejected())?;
    for argument in &mut spec.arguments {
        *argument = argument.replace(&guest_path, quoted.trim_matches('"'));
    }
    for (_, value) in spec.environment.iter_mut().filter(|(_, value)| *value == guest_path) {
        host_path.clone_into(value);
    }
    spec.stdin = serde_json::to_vec(&spec.input.guest_view(Some(&descriptor)))
        .map_err(|_| protocol_rejected())?;
    Ok(Some(directory))
}

pub fn verify_staged_for_launch(
    share: &mut WorktreeShare,
    input: &AgentRunInput,
    stdin: &[u8],
) -> Result<()> {
    let Some(descriptor) = launch_descriptor(input, stdin)? else {
        return Ok(());
    };
    let verified = read_staged_conflict_bundle(share, &descriptor);
    discard_staged_on_error(share, verified)
}
