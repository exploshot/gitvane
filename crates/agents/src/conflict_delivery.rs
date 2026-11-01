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
    CONFLICT_AGENT_STAGES_PER_PATH, MAX_CONFLICT_AGENT_BLOB_BYTES,
    MAX_CONFLICT_AGENT_METADATA_BYTES, MAX_CONFLICT_AGENT_PATHS,
};
use shared_types::{
    ConflictAgentBundle, ConflictAgentNodeIdentity, ConflictAgentPath, ConflictAgentStages,
    ConflictBlob,
};
use std::io::{self, BufWriter, Write};

pub const STAGED_CONFLICT_BUNDLE_FILE_PREFIX: &str = ".gitvane-conflict-bundle-";
pub const STAGED_CONFLICT_BUNDLE_PATH_ENV: &str = "GITVANE_CONFLICT_BUNDLE_PATH";
const STAGED_CONFLICT_BUNDLE_FILE_SUFFIX: &str = ".json";
const STAGED_CONFLICT_BUNDLE_MODE: RawMode = 0o444;
const STAGE_WRITE_BUFFER_BYTES: usize = 64 * 1024;
const MAX_JSON_ESCAPE_BYTES: usize = r"\u0000".len();
const GUEST_BUNDLE_JSON_FRAME_BYTES: usize =
    r#"{"node":{"stackId":"","operationId":"","branchName":""},"paths":[]}"#.len();
const GUEST_PATH_JSON_FRAME_BYTES: usize =
    r#"{"path":"","stages":{"ancestor":null,"ours":null,"theirs":null}}"#.len();
const GUEST_BLOB_JSON_FRAME_BYTES: usize = r#"{"oid":"","mode":4294967295,"content":""}"#.len();
const JSON_NULL_BYTES: usize = "null".len();
const JSON_SEPARATOR_BYTES: usize = ",".len();
pub const MAX_STAGED_CONFLICT_BUNDLE_METADATA_BYTES: usize = MAX_CONFLICT_AGENT_METADATA_BYTES
    * MAX_JSON_ESCAPE_BYTES
    + GUEST_BUNDLE_JSON_FRAME_BYTES
    + MAX_CONFLICT_AGENT_PATHS
        * (GUEST_PATH_JSON_FRAME_BYTES
            + CONFLICT_AGENT_STAGES_PER_PATH * (GUEST_BLOB_JSON_FRAME_BYTES - JSON_NULL_BYTES))
    + (MAX_CONFLICT_AGENT_PATHS - 1) * JSON_SEPARATOR_BYTES;
pub const MAX_STAGED_CONFLICT_BUNDLE_BYTES: usize = MAX_CONFLICT_AGENT_PATHS
    * CONFLICT_AGENT_STAGES_PER_PATH
    * MAX_CONFLICT_AGENT_BLOB_BYTES.div_ceil(3)
    * 4
    + MAX_STAGED_CONFLICT_BUNDLE_METADATA_BYTES;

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

fn checked_staged_bundle_size(bundle: &ConflictAgentBundle) -> Result<usize> {
    let mut counter = CountingWriter::default();
    serialize_guest_bundle(bundle, &mut counter).map_err(|_| protocol_rejected())?;
    let content_bytes = bundle
        .paths()
        .iter()
        .flat_map(|path| [&path.stages.ancestor, &path.stages.ours, &path.stages.theirs])
        .flatten()
        .try_fold(0_usize, |total, blob| {
            total.checked_add(blob.content.len().div_ceil(3) * 4).ok_or_else(protocol_rejected)
        })?;
    let limit = content_bytes
        .checked_add(MAX_STAGED_CONFLICT_BUNDLE_METADATA_BYTES)
        .ok_or_else(protocol_rejected)?
        .min(MAX_STAGED_CONFLICT_BUNDLE_BYTES);
    if counter.bytes > limit {
        return Err(Error::MicroVmRefused {
            stage: MicroVmStage::Preflight,
            reason: MicroVmRefusal::GuestTaskInputTooLarge {
                input_bytes: counter.bytes,
                limit_bytes: limit,
            },
        });
    }
    Ok(counter.bytes)
}

pub fn describe_conflict_bundle(bundle: &ConflictAgentBundle) -> Result<ConflictBundleFile> {
    let counted_bytes = checked_staged_bundle_size(bundle)?;
    let mut digest = DigestWriter::new(io::sink());
    serialize_guest_bundle(bundle, &mut digest).map_err(|_| protocol_rejected())?;
    let (sha256, bytes) = digest.finish().map_err(|_| protocol_rejected())?;
    if bytes != counted_bytes {
        return Err(protocol_rejected());
    }
    Ok(ConflictBundleFile { path: guest_path()?, sha256, bytes })
}

pub fn guest_stdin_bytes(input: &AgentRunInput) -> Result<Vec<u8>> {
    let reference = input.conflict_bundle().map(describe_conflict_bundle).transpose()?;
    serde_json::to_vec(&input.guest_view(reference.as_ref())).map_err(|_| protocol_rejected())
}

pub(crate) fn staged_bundle_reference(stdin: &[u8]) -> Result<Option<ConflictBundleFile>> {
    serde_json::from_slice::<StdinReference>(stdin)
        .map(|reference| reference.conflict_bundle_file)
        .map_err(|_| protocol_rejected())
}

pub fn stage_conflict_bundle(
    share: &mut WorktreeShare,
    bundle: &ConflictAgentBundle,
    expected: &ConflictBundleFile,
) -> Result<()> {
    if checked_staged_bundle_size(bundle)? != expected.bytes {
        return Err(digest_mismatch());
    }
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
    let reference = staged_bundle_reference(stdin)?.ok_or_else(protocol_rejected)?;
    stage_conflict_bundle(share, bundle, &reference)
}
