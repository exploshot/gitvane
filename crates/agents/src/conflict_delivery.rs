use crate::microvm::protocol::SHARE_MOUNT_POINT;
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

pub const STAGED_CONFLICT_BUNDLE_FILE: &str = ".gitvane-conflict-bundle.json";
const STAGED_CONFLICT_BUNDLE_MODE: RawMode = 0o444;
const STAGE_WRITE_BUFFER_BYTES: usize = 64 * 1024;
const SHA256_HEX_BYTES: usize = 64;
pub const MAX_STAGED_CONFLICT_BUNDLE_BYTES: usize = 32 * 1024 * 1024;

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

#[derive(Default)]
struct CountingWriter {
    bytes: usize,
}

impl Write for CountingWriter {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.bytes = self.bytes.saturating_add(buffer.len());
        Ok(buffer.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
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

fn guest_path() -> String {
    format!("{SHARE_MOUNT_POINT}/{STAGED_CONFLICT_BUNDLE_FILE}")
}

fn checked_size(bytes: usize, limit_bytes: usize) -> Result<()> {
    if bytes > limit_bytes {
        return Err(Error::MicroVmRefused {
            stage: MicroVmStage::Preflight,
            reason: MicroVmRefusal::GuestTaskInputTooLarge { input_bytes: bytes, limit_bytes },
        });
    }
    Ok(())
}

pub fn describe_conflict_bundle(bundle: &ConflictAgentBundle) -> Result<ConflictBundleFile> {
    describe_conflict_bundle_within(bundle, MAX_STAGED_CONFLICT_BUNDLE_BYTES)
}

pub fn describe_conflict_bundle_within(
    bundle: &ConflictAgentBundle,
    limit_bytes: usize,
) -> Result<ConflictBundleFile> {
    let mut counter = CountingWriter::default();
    serialize_guest_bundle(bundle, &mut counter).map_err(|_| protocol_rejected())?;
    checked_size(counter.bytes, limit_bytes)?;
    let mut digest = DigestWriter::new(io::sink());
    serialize_guest_bundle(bundle, &mut digest).map_err(|_| protocol_rejected())?;
    let (sha256, bytes) = digest.finish().map_err(|_| protocol_rejected())?;
    if bytes != counter.bytes {
        return Err(protocol_rejected());
    }
    Ok(ConflictBundleFile { path: guest_path(), sha256, bytes })
}

pub fn guest_stdin_bytes(input: &AgentRunInput) -> Result<Vec<u8>> {
    let reference = input.conflict_bundle().map(describe_conflict_bundle).transpose()?;
    serde_json::to_vec(&input.guest_view(reference.as_ref())).map_err(|_| protocol_rejected())
}

pub fn stage_conflict_bundle(
    share: &mut WorktreeShare,
    bundle: &ConflictAgentBundle,
    expected: &ConflictBundleFile,
) -> Result<()> {
    if expected.path != guest_path() {
        return Err(protocol_rejected());
    }
    let mut produced = None;
    share.stage_file(STAGED_CONFLICT_BUNDLE_FILE, STAGED_CONFLICT_BUNDLE_MODE, |file| {
        let mut writer =
            DigestWriter::new(BufWriter::with_capacity(STAGE_WRITE_BUFFER_BYTES, file));
        serialize_guest_bundle(bundle, &mut writer)?;
        produced = Some(writer.finish()?);
        Ok(())
    })?;
    let verified = produced
        .ok_or_else(protocol_rejected)
        .and_then(|(sha256, bytes)| matches_descriptor(expected, sha256, bytes))
        .and_then(|()| read_staged_conflict_bundle(share, expected));
    discard_staged_on_error(share, verified)
}

pub fn read_staged_conflict_bundle(
    share: &WorktreeShare,
    descriptor: &ConflictBundleFile,
) -> Result<()> {
    if descriptor.path != guest_path() {
        return Err(protocol_rejected());
    }
    let Some((sha256, bytes)) = share.staged_file_digest(STAGED_CONFLICT_BUNDLE_FILE)? else {
        return Err(staged_bundle_mismatch(descriptor, format!("{:x}", Sha256::digest(b"")), 0));
    };
    matches_descriptor(descriptor, sha256, bytes)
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
    if descriptor.path != guest_path()
        || descriptor.sha256.len() != SHA256_HEX_BYTES
        || !descriptor.sha256.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Err(protocol_rejected());
    }
    checked_size(descriptor.bytes, MAX_STAGED_CONFLICT_BUNDLE_BYTES)?;
    Ok(Some(descriptor))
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
    stage_conflict_bundle(share, bundle, &descriptor)
}

pub fn verify_staged_for_launch(
    share: &mut WorktreeShare,
    input: &AgentRunInput,
    stdin: &[u8],
) -> Result<()> {
    let Some(descriptor) = launch_descriptor(input, stdin)? else {
        if share.staged_file_present(STAGED_CONFLICT_BUNDLE_FILE)? {
            return Err(protocol_rejected());
        }
        return Ok(());
    };
    let verified = read_staged_conflict_bundle(share, &descriptor);
    discard_staged_on_error(share, verified)
}
