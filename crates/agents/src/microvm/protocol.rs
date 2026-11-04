use std::{collections::VecDeque, io::Read};

use serde::{Deserialize, Serialize};
use shared_errors::{Error, MicroVmRefusal, MicroVmSessionId, MicroVmStage, Result};
use shared_types::microvm::MAX_SESSION_EVENT_BYTES;
use subtle::ConstantTimeEq;

pub const PROTOCOL_VERSION: u8 = 1;
pub const FRAME_LENGTH_PREFIX_BYTES: usize = 4;
pub const FRAME_VERSION_BYTES: usize = 1;
pub const FRAME_CHANNEL_BYTES: usize = 1;
pub const SESSION_ID_BYTES: usize = 32;
pub const FRAME_SEQUENCE_BYTES: usize = 8;
pub const FRAME_METADATA_BYTES: usize = FRAME_VERSION_BYTES
    + FRAME_CHANNEL_BYTES
    + SESSION_ID_BYTES
    + HOST_NONCE_BYTES
    + FRAME_SEQUENCE_BYTES;
pub const MAX_FRAME_PAYLOAD_BYTES: usize = MAX_SESSION_EVENT_BYTES;
pub const MAX_EGRESS_FRAME_PAYLOAD_BYTES: usize = 4 * 1024 * 1024;
pub const HOST_NONCE_BYTES: usize = 32;
pub const SHARE_CHALLENGE_HEX_BYTES: usize = HOST_NONCE_BYTES * 2;
pub const MANIFEST_DIGEST_HEX_BYTES: usize = 64;
pub const SHARE_MOUNT_POINT: &str = "/worktree";
pub const SHARE_FILESYSTEM: &str = "virtiofs";
pub const SHARE_TAG: &str = "gitvane-worktree";
pub const DEFAULT_STDIO_QUEUE_FRAMES: usize = 16;
pub const DEFAULT_CONTROL_QUEUE_FRAMES: usize = 8;
pub const DEFAULT_MCP_QUEUE_FRAMES: usize = 8;
pub const DEFAULT_EGRESS_QUEUE_FRAMES: usize = 8;
pub const MAX_QUEUE_FRAMES_PER_CHANNEL: usize = 64;
const MOUNT_ROOT_FIELD: &str = "mount_root";
const VERSION_FIELD: &str = "version";

const STDOUT_CHANNEL_ID: u8 = 1;
const STDERR_CHANNEL_ID: u8 = 2;
const STDIN_CHANNEL_ID: u8 = 3;
const CONTROL_CHANNEL_ID: u8 = 4;
const MCP_CHANNEL_ID: u8 = 5;
const EGRESS_CHANNEL_ID: u8 = 6;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StdioChannel {
    Stdout,
    Stderr,
    Stdin,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GuestChannel {
    Stdio(StdioChannel),
    Control,
    Mcp,
    Egress,
}

impl GuestChannel {
    fn id(self) -> u8 {
        match self {
            Self::Stdio(StdioChannel::Stdout) => STDOUT_CHANNEL_ID,
            Self::Stdio(StdioChannel::Stderr) => STDERR_CHANNEL_ID,
            Self::Stdio(StdioChannel::Stdin) => STDIN_CHANNEL_ID,
            Self::Control => CONTROL_CHANNEL_ID,
            Self::Mcp => MCP_CHANNEL_ID,
            Self::Egress => EGRESS_CHANNEL_ID,
        }
    }

    fn index(self) -> usize {
        usize::from(self.id() - STDOUT_CHANNEL_ID)
    }

    fn from_id(id: u8) -> Result<Self> {
        match id {
            STDOUT_CHANNEL_ID => Ok(Self::Stdio(StdioChannel::Stdout)),
            STDERR_CHANNEL_ID => Ok(Self::Stdio(StdioChannel::Stderr)),
            STDIN_CHANNEL_ID => Ok(Self::Stdio(StdioChannel::Stdin)),
            CONTROL_CHANNEL_ID => Ok(Self::Control),
            MCP_CHANNEL_ID => Ok(Self::Mcp),
            EGRESS_CHANNEL_ID => Ok(Self::Egress),
            _ => Err(invalid_frame()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameLimits {
    max_payload_bytes: usize,
}

impl FrameLimits {
    pub fn new(max_payload_bytes: usize) -> Result<Self> {
        if max_payload_bytes == 0 || max_payload_bytes > MAX_EGRESS_FRAME_PAYLOAD_BYTES {
            return Err(invalid_frame());
        }
        Ok(Self { max_payload_bytes })
    }

    pub fn egress() -> Self {
        Self { max_payload_bytes: MAX_EGRESS_FRAME_PAYLOAD_BYTES }
    }

    pub fn max_payload_bytes(self) -> usize {
        self.max_payload_bytes
    }
}

impl Default for FrameLimits {
    fn default() -> Self {
        Self { max_payload_bytes: MAX_FRAME_PAYLOAD_BYTES }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuestFrame {
    channel: GuestChannel,
    session_id: MicroVmSessionId,
    nonce: [u8; HOST_NONCE_BYTES],
    sequence: u64,
    payload: Vec<u8>,
}

impl GuestFrame {
    pub fn new(
        channel: GuestChannel,
        session_id: MicroVmSessionId,
        nonce: [u8; HOST_NONCE_BYTES],
        sequence: u64,
        payload: Vec<u8>,
        limits: FrameLimits,
    ) -> Result<Self> {
        if payload.len() > limits.max_payload_bytes
            || (channel != GuestChannel::Egress && payload.len() > MAX_FRAME_PAYLOAD_BYTES)
            || sequence == 0
        {
            return Err(invalid_frame());
        }
        Ok(Self { channel, session_id, nonce, sequence, payload })
    }

    pub fn session_id(&self) -> &MicroVmSessionId {
        &self.session_id
    }

    pub fn nonce(&self) -> &[u8; HOST_NONCE_BYTES] {
        &self.nonce
    }

    pub fn sequence(&self) -> u64 {
        self.sequence
    }

    pub fn channel(&self) -> GuestChannel {
        self.channel
    }

    pub fn payload(&self) -> &[u8] {
        &self.payload
    }

    pub fn encode(&self, limits: FrameLimits) -> Result<Vec<u8>> {
        if self.payload.len() > limits.max_payload_bytes
            || (self.channel != GuestChannel::Egress
                && self.payload.len() > MAX_FRAME_PAYLOAD_BYTES)
        {
            return Err(invalid_frame());
        }
        let body_len =
            FRAME_METADATA_BYTES.checked_add(self.payload.len()).ok_or_else(invalid_frame)?;
        let body_len_u32 = u32::try_from(body_len).map_err(|_| invalid_frame())?;
        let capacity = FRAME_LENGTH_PREFIX_BYTES.checked_add(body_len).ok_or_else(invalid_frame)?;
        let mut bytes = Vec::with_capacity(capacity);
        bytes.extend_from_slice(&body_len_u32.to_be_bytes());
        bytes.push(PROTOCOL_VERSION);
        bytes.push(self.channel.id());
        bytes.extend_from_slice(self.session_id.as_str().as_bytes());
        bytes.extend_from_slice(&self.nonce);
        bytes.extend_from_slice(&self.sequence.to_be_bytes());
        bytes.extend_from_slice(&self.payload);
        Ok(bytes)
    }

    pub fn decode(bytes: &[u8], limits: FrameLimits) -> Result<Self> {
        let prefix: [u8; FRAME_LENGTH_PREFIX_BYTES] = bytes
            .get(..FRAME_LENGTH_PREFIX_BYTES)
            .ok_or_else(invalid_frame)?
            .try_into()
            .map_err(|_| invalid_frame())?;
        let total_len = checked_frame_len(prefix, limits)?;
        if bytes.len() != total_len {
            return Err(invalid_frame());
        }
        let header_end = FRAME_LENGTH_PREFIX_BYTES + FRAME_METADATA_BYTES;
        let header = bytes.get(FRAME_LENGTH_PREFIX_BYTES..header_end).ok_or_else(invalid_frame)?;
        let (channel, session_id, nonce, sequence) = parse_header(header)?;
        let payload = bytes.get(header_end..).ok_or_else(invalid_frame)?.to_vec();
        Self::new(channel, session_id, nonce, sequence, payload, limits)
    }

    pub fn read_from(reader: &mut impl Read, limits: FrameLimits) -> Result<Self> {
        let mut prefix = [0; FRAME_LENGTH_PREFIX_BYTES];
        reader.read_exact(&mut prefix).map_err(frame_read_error)?;
        let total_len = checked_frame_len(prefix, limits)?;
        let mut header = [0; FRAME_METADATA_BYTES];
        reader.read_exact(&mut header).map_err(frame_read_error)?;
        let (channel, session_id, nonce, sequence) = parse_header(&header)?;
        let payload_len = total_len - FRAME_LENGTH_PREFIX_BYTES - FRAME_METADATA_BYTES;
        if channel != GuestChannel::Egress && payload_len > MAX_FRAME_PAYLOAD_BYTES {
            return Err(invalid_frame());
        }
        let mut payload = vec![0; payload_len];
        reader.read_exact(&mut payload).map_err(frame_read_error)?;
        Self::new(channel, session_id, nonce, sequence, payload, limits)
    }
}

fn parse_header(
    header: &[u8],
) -> Result<(GuestChannel, MicroVmSessionId, [u8; HOST_NONCE_BYTES], u64)> {
    verify_version(*header.first().ok_or_else(invalid_frame)?, MicroVmStage::Stream)?;
    let channel =
        GuestChannel::from_id(*header.get(FRAME_VERSION_BYTES).ok_or_else(invalid_frame)?)?;
    let session_start = FRAME_VERSION_BYTES + FRAME_CHANNEL_BYTES;
    let session_end = session_start + SESSION_ID_BYTES;
    let session_bytes = header.get(session_start..session_end).ok_or_else(invalid_frame)?;
    let session_id = MicroVmSessionId::try_from(
        std::str::from_utf8(session_bytes).map_err(|_| invalid_frame())?.to_owned(),
    )
    .map_err(|_| invalid_frame())?;
    let nonce_end = session_end + HOST_NONCE_BYTES;
    let nonce = header
        .get(session_end..nonce_end)
        .ok_or_else(invalid_frame)?
        .try_into()
        .map_err(|_| invalid_frame())?;
    let sequence_bytes: [u8; FRAME_SEQUENCE_BYTES] = header
        .get(nonce_end..)
        .ok_or_else(invalid_frame)?
        .try_into()
        .map_err(|_| invalid_frame())?;
    let sequence = u64::from_be_bytes(sequence_bytes);
    if sequence == 0 {
        return Err(invalid_frame());
    }
    Ok((channel, session_id, nonce, sequence))
}

fn checked_frame_len(
    prefix: [u8; FRAME_LENGTH_PREFIX_BYTES],
    limits: FrameLimits,
) -> Result<usize> {
    let body_len = usize::try_from(u32::from_be_bytes(prefix)).map_err(|_| invalid_frame())?;
    if body_len < FRAME_METADATA_BYTES || body_len - FRAME_METADATA_BYTES > limits.max_payload_bytes
    {
        return Err(invalid_frame());
    }
    FRAME_LENGTH_PREFIX_BYTES.checked_add(body_len).ok_or_else(invalid_frame)
}

#[derive(Debug)]
pub struct GuestFrameValidator {
    session_id: MicroVmSessionId,
    nonce: [u8; HOST_NONCE_BYTES],
    last_sequences: [u64; EGRESS_CHANNEL_ID as usize],
}

impl GuestFrameValidator {
    pub fn new(session_id: MicroVmSessionId, nonce: [u8; HOST_NONCE_BYTES]) -> Self {
        Self { session_id, nonce, last_sequences: [0; EGRESS_CHANNEL_ID as usize] }
    }

    pub fn accept(&mut self, frame: &GuestFrame) -> Result<()> {
        if frame.session_id != self.session_id
            || frame.nonce != self.nonce
            || frame.sequence <= self.last_sequences[frame.channel.index()]
        {
            return Err(invalid_frame());
        }
        self.last_sequences[frame.channel.index()] = frame.sequence;
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GuestHandshake {
    pub version: u8,
    pub session_id: MicroVmSessionId,
    pub nonce: Vec<u8>,
    pub manifest_digest: String,
    #[serde(default)]
    pub mount_root: Option<MountReport>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MountReport {
    pub mount_point: String,
    pub filesystem: String,
    pub tag: String,
    pub challenge: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MountIdentity {
    pub sha256: String,
}

impl GuestHandshake {
    pub fn decode(payload: &[u8]) -> Result<Self> {
        let value: serde_json::Value =
            serde_json::from_slice(payload).map_err(|_| Error::MicroVmRefused {
                stage: MicroVmStage::Handshake,
                reason: MicroVmRefusal::InvalidGuestProtocol,
            })?;
        let version = value
            .get(VERSION_FIELD)
            .and_then(serde_json::Value::as_u64)
            .and_then(|version| u8::try_from(version).ok())
            .ok_or_else(|| Error::MicroVmRefused {
                stage: MicroVmStage::Handshake,
                reason: MicroVmRefusal::InvalidGuestProtocol,
            })?;
        verify_version(version, MicroVmStage::Handshake)?;
        if let Some(root) = value.get(MOUNT_ROOT_FIELD) {
            serde_json::from_value::<Option<MountReport>>(root.clone()).map(drop).map_err(
                |_| Error::MicroVmRefused {
                    stage: MicroVmStage::Mount,
                    reason: MicroVmRefusal::ShareMountMismatch,
                },
            )?;
        }
        serde_json::from_value(value).map_err(|_| Error::MicroVmRefused {
            stage: MicroVmStage::Handshake,
            reason: MicroVmRefusal::InvalidGuestProtocol,
        })
    }

    pub fn verify_mount_root(&self, expected_challenge: &str) -> Result<()> {
        if !matches!(&self.mount_root, Some(report)
            if report.mount_point == SHARE_MOUNT_POINT
                && report.filesystem == SHARE_FILESYSTEM
                && report.tag == SHARE_TAG
                && report.challenge.len() == SHARE_CHALLENGE_HEX_BYTES
                && expected_challenge.len() == SHARE_CHALLENGE_HEX_BYTES
                && bool::from(report.challenge.as_bytes().ct_eq(expected_challenge.as_bytes())))
        {
            return Err(Error::MicroVmRefused {
                stage: MicroVmStage::Mount,
                reason: MicroVmRefusal::ShareMountMismatch,
            });
        }
        Ok(())
    }

    pub fn verify(&self, session: &MicroVmSessionId, nonce: &[u8], manifest: &str) -> Result<()> {
        verify_version(self.version, MicroVmStage::Handshake)?;
        if nonce.len() != HOST_NONCE_BYTES
            || self.nonce.len() != HOST_NONCE_BYTES
            || manifest.len() != MANIFEST_DIGEST_HEX_BYTES
            || !manifest.bytes().all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
            || self.manifest_digest.len() != MANIFEST_DIGEST_HEX_BYTES
            || !self
                .manifest_digest
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
            || &self.session_id != session
            || self.nonce.as_slice() != nonce
            || self.manifest_digest != manifest
        {
            return Err(Error::MicroVmRefused {
                stage: MicroVmStage::Handshake,
                reason: MicroVmRefusal::InvalidGuestProtocol,
            });
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QueueLimits {
    pub stdio_frames: usize,
    pub control_frames: usize,
    pub mcp_frames: usize,
    pub egress_frames: usize,
}

impl Default for QueueLimits {
    fn default() -> Self {
        Self {
            stdio_frames: DEFAULT_STDIO_QUEUE_FRAMES,
            control_frames: DEFAULT_CONTROL_QUEUE_FRAMES,
            mcp_frames: DEFAULT_MCP_QUEUE_FRAMES,
            egress_frames: DEFAULT_EGRESS_QUEUE_FRAMES,
        }
    }
}

#[derive(Debug, Default)]
pub struct ChannelQueues {
    stdout: VecDeque<GuestFrame>,
    stderr: VecDeque<GuestFrame>,
    stdin: VecDeque<GuestFrame>,
    control: VecDeque<GuestFrame>,
    mcp: VecDeque<GuestFrame>,
    egress: VecDeque<GuestFrame>,
    limits: QueueLimits,
}

impl ChannelQueues {
    pub fn new(limits: QueueLimits) -> Result<Self> {
        if [limits.stdio_frames, limits.control_frames, limits.mcp_frames, limits.egress_frames]
            .iter()
            .any(|capacity| *capacity == 0 || *capacity > MAX_QUEUE_FRAMES_PER_CHANNEL)
        {
            return Err(invalid_frame());
        }
        Ok(Self { limits, ..Self::default() })
    }

    pub fn try_push(&mut self, frame: GuestFrame) -> std::result::Result<(), GuestFrame> {
        let channel = frame.channel();
        let capacity = self.capacity(channel);
        let queue = self.queue_mut(channel);
        if queue.len() >= capacity {
            return Err(frame);
        }
        queue.push_back(frame);
        Ok(())
    }

    pub fn pop(&mut self, channel: GuestChannel) -> Option<GuestFrame> {
        self.queue_mut(channel).pop_front()
    }

    pub fn len(&self, channel: GuestChannel) -> usize {
        match channel {
            GuestChannel::Stdio(StdioChannel::Stdout) => self.stdout.len(),
            GuestChannel::Stdio(StdioChannel::Stderr) => self.stderr.len(),
            GuestChannel::Stdio(StdioChannel::Stdin) => self.stdin.len(),
            GuestChannel::Control => self.control.len(),
            GuestChannel::Mcp => self.mcp.len(),
            GuestChannel::Egress => self.egress.len(),
        }
    }

    fn capacity(&self, channel: GuestChannel) -> usize {
        match channel {
            GuestChannel::Stdio(_) => self.limits.stdio_frames,
            GuestChannel::Control => self.limits.control_frames,
            GuestChannel::Mcp => self.limits.mcp_frames,
            GuestChannel::Egress => self.limits.egress_frames,
        }
    }

    fn queue_mut(&mut self, channel: GuestChannel) -> &mut VecDeque<GuestFrame> {
        match channel {
            GuestChannel::Stdio(StdioChannel::Stdout) => &mut self.stdout,
            GuestChannel::Stdio(StdioChannel::Stderr) => &mut self.stderr,
            GuestChannel::Stdio(StdioChannel::Stdin) => &mut self.stdin,
            GuestChannel::Control => &mut self.control,
            GuestChannel::Mcp => &mut self.mcp,
            GuestChannel::Egress => &mut self.egress,
        }
    }
}

fn verify_version(observed: u8, stage: MicroVmStage) -> Result<()> {
    if observed != PROTOCOL_VERSION {
        return Err(Error::MicroVmRefused {
            stage,
            reason: MicroVmRefusal::GuestProtocolVersionSkew {
                expected: PROTOCOL_VERSION,
                observed,
            },
        });
    }
    Ok(())
}

fn frame_read_error(error: std::io::Error) -> Error {
    if error.kind() == std::io::ErrorKind::UnexpectedEof {
        return Error::MicroVmRefused {
            stage: MicroVmStage::Stream,
            reason: MicroVmRefusal::GuestStreamClosed,
        };
    }
    invalid_frame()
}

fn invalid_frame() -> Error {
    Error::MicroVmRefused {
        stage: MicroVmStage::Stream,
        reason: MicroVmRefusal::InvalidGuestProtocol,
    }
}
