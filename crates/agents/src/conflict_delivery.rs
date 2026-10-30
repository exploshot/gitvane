use crate::microvm::protocol::{HOST_NONCE_BYTES, SHARE_MOUNT_POINT};
use crate::microvm::share::WorktreeShare;
use base64::display::Base64Display;
use base64::engine::general_purpose::STANDARD;
use rustix::fs::RawMode;
use serde::{Deserialize, Serialize, Serializer};
use sha2::{Digest, Sha256};
use shared_errors::{AgentToolingRejection, Error, MicroVmRefusal, MicroVmStage, Result};
use shared_types::agent_runtime::AgentRunInput;
use shared_types::conflict_agent::{
    MAX_CONFLICT_AGENT_CONTENT_BYTES, MAX_CONFLICT_AGENT_PATH_BYTES, MAX_CONFLICT_AGENT_PATHS,
};
use shared_types::{
    ConflictAgentBundle, ConflictAgentNodeIdentity, ConflictAgentPath, ConflictAgentStages,
    ConflictBlob,
};
use std::io::{self, BufWriter, Write};

pub const STAGED_CONFLICT_BUNDLE_FILE_PREFIX: &str = ".gitvane-conflict-bundle-";
const STAGED_CONFLICT_BUNDLE_FILE_SUFFIX: &str = ".json";
const MAX_UNBOUNDED_FRAMING_BYTES: usize = MAX_CONFLICT_AGENT_PATH_BYTES;
const STAGED_CONFLICT_BUNDLE_MODE: RawMode = 0o444;
const STAGE_WRITE_BUFFER_BYTES: usize = 64 * 1024;
const BASE64_PLAIN_BLOCK_BYTES: usize = 3;
const BASE64_ENCODED_BLOCK_BYTES: usize = 4;
const FRAMING_BYTES_PER_PATH: usize = 64 * 1024;
const NODE_FRAMING_BYTES: usize = 64 * 1024;
const MAX_JSON_ESCAPED_BYTE_WIDTH: usize = 6;
pub const BASE_STAGED_CONFLICT_BUNDLE_BYTES: usize = MAX_CONFLICT_AGENT_CONTENT_BYTES
    .div_ceil(BASE64_PLAIN_BLOCK_BYTES)
    * BASE64_ENCODED_BLOCK_BYTES
    + MAX_CONFLICT_AGENT_PATHS * FRAMING_BYTES_PER_PATH
    + NODE_FRAMING_BYTES;
pub const MAX_STAGED_CONFLICT_BUNDLE_BYTES: usize =
    BASE_STAGED_CONFLICT_BUNDLE_BYTES + MAX_UNBOUNDED_FRAMING_BYTES * MAX_JSON_ESCAPED_BYTE_WIDTH;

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

fn digest_mismatch() -> Error {
    Error::MicroVmRefused { stage: MicroVmStage::Mount, reason: MicroVmRefusal::UnsafeWorktree }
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

fn checked_size(bytes: usize, limit_bytes: usize) -> Result<()> {
    if bytes > limit_bytes {
        return Err(Error::MicroVmRefused {
            stage: MicroVmStage::Preflight,
            reason: MicroVmRefusal::GuestTaskInputTooLarge { input_bytes: bytes, limit_bytes },
        });
    }
    Ok(())
}

fn unbounded_framing_bytes(bundle: &ConflictAgentBundle) -> usize {
    let node = bundle.node();
    let mut bytes = node.stack_id.as_str().len().saturating_add(node.operation_id.as_str().len());
    for entry in bundle.paths() {
        for blob in [
            entry.stages.ancestor.as_ref(),
            entry.stages.ours.as_ref(),
            entry.stages.theirs.as_ref(),
        ]
        .into_iter()
        .flatten()
        {
            bytes = bytes.saturating_add(blob.oid.len());
        }
    }
    bytes
}

pub fn describe_conflict_bundle(bundle: &ConflictAgentBundle) -> Result<ConflictBundleFile> {
    checked_size(unbounded_framing_bytes(bundle), MAX_UNBOUNDED_FRAMING_BYTES)?;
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
    Ok(ConflictBundleFile { path: guest_path()?, sha256, bytes })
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
    let name = expected
        .path
        .strip_prefix(SHARE_MOUNT_POINT)
        .and_then(|path| path.strip_prefix('/'))
        .and_then(|path| path.strip_prefix(STAGED_CONFLICT_BUNDLE_FILE_PREFIX))
        .and_then(|path| path.strip_suffix(STAGED_CONFLICT_BUNDLE_FILE_SUFFIX))
        .filter(|nonce| {
            nonce.len() == HOST_NONCE_BYTES * 2
                && nonce.bytes().all(|byte| byte.is_ascii_hexdigit())
        })
        .map(|_| &expected.path[SHARE_MOUNT_POINT.len() + 1..])
        .ok_or_else(digest_mismatch)?;
    if share.has_staged_file(name) {
        let (sha256, bytes) = share.staged_file_digest(name)?;
        if sha256 == expected.sha256 && bytes == expected.bytes {
            return Ok(());
        }
        return Err(digest_mismatch());
    }
    share.stage_file(name, STAGED_CONFLICT_BUNDLE_MODE, &expected.sha256, expected.bytes, |file| {
        let mut writer = BufWriter::with_capacity(STAGE_WRITE_BUFFER_BYTES, file);
        serialize_guest_bundle(bundle, &mut writer)?;
        writer.flush()
    })
}

pub fn stage_for_launch(
    share: &mut WorktreeShare,
    input: &AgentRunInput,
    stdin: &[u8],
) -> Result<()> {
    let Some(bundle) = input.conflict_bundle() else {
        return Ok(());
    };
    let reference = serde_json::from_slice::<StdinReference>(stdin)
        .map_err(|_| protocol_rejected())?
        .conflict_bundle_file
        .ok_or_else(protocol_rejected)?;
    stage_conflict_bundle(share, bundle, &reference)
}
