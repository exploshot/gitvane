use std::collections::VecDeque;

use shared_errors::{Error, MicroVmRefusal, MicroVmSessionId, MicroVmStage, Result};
use shared_types::microvm::MAX_SESSION_EVENT_BYTES;

pub const PROTOCOL_VERSION: u8 = 1;
pub const FRAME_LENGTH_PREFIX_BYTES: usize = 4;
pub const FRAME_METADATA_BYTES: usize = 2;
pub const MAX_FRAME_PAYLOAD_BYTES: usize = MAX_SESSION_EVENT_BYTES;
pub const HOST_NONCE_BYTES: usize = 32;
pub const MANIFEST_DIGEST_HEX_BYTES: usize = 64;
pub const DEFAULT_STDIO_QUEUE_FRAMES: usize = 16;
pub const DEFAULT_CONTROL_QUEUE_FRAMES: usize = 8;
pub const DEFAULT_MCP_QUEUE_FRAMES: usize = 8;
pub const DEFAULT_EGRESS_QUEUE_FRAMES: usize = 8;
pub const MAX_QUEUE_FRAMES_PER_CHANNEL: usize = 64;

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
        if max_payload_bytes == 0 || max_payload_bytes > MAX_FRAME_PAYLOAD_BYTES {
            return Err(invalid_frame());
        }
        Ok(Self { max_payload_bytes })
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
    payload: Vec<u8>,
}

impl GuestFrame {
    pub fn new(channel: GuestChannel, payload: Vec<u8>, limits: FrameLimits) -> Result<Self> {
        if payload.len() > limits.max_payload_bytes {
            return Err(invalid_frame());
        }
        Ok(Self { channel, payload })
    }

    pub fn channel(&self) -> GuestChannel {
        self.channel
    }

    pub fn payload(&self) -> &[u8] {
        &self.payload
    }

    pub fn encode(&self, limits: FrameLimits) -> Result<Vec<u8>> {
        if self.payload.len() > limits.max_payload_bytes {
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
        bytes.extend_from_slice(&self.payload);
        Ok(bytes)
    }

    pub fn decode(bytes: &[u8], limits: FrameLimits) -> Result<Self> {
        let prefix: [u8; FRAME_LENGTH_PREFIX_BYTES] = bytes
            .get(..FRAME_LENGTH_PREFIX_BYTES)
            .ok_or_else(invalid_frame)?
            .try_into()
            .map_err(|_| invalid_frame())?;
        let body_len = usize::try_from(u32::from_be_bytes(prefix)).map_err(|_| invalid_frame())?;
        if body_len < FRAME_METADATA_BYTES
            || body_len - FRAME_METADATA_BYTES > limits.max_payload_bytes
        {
            return Err(invalid_frame());
        }
        let total_len =
            FRAME_LENGTH_PREFIX_BYTES.checked_add(body_len).ok_or_else(invalid_frame)?;
        if bytes.len() != total_len {
            return Err(invalid_frame());
        }
        let version = bytes.get(FRAME_LENGTH_PREFIX_BYTES).ok_or_else(invalid_frame)?;
        if *version != PROTOCOL_VERSION {
            return Err(invalid_frame());
        }
        let channel_id = bytes.get(FRAME_LENGTH_PREFIX_BYTES + 1).ok_or_else(invalid_frame)?;
        let channel = GuestChannel::from_id(*channel_id)?;
        let payload = bytes
            .get(FRAME_LENGTH_PREFIX_BYTES + FRAME_METADATA_BYTES..)
            .ok_or_else(invalid_frame)?
            .to_vec();
        Self::new(channel, payload, limits)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuestHandshake {
    pub version: u8,
    pub session_id: MicroVmSessionId,
    pub nonce: Vec<u8>,
    pub manifest_digest: String,
}

impl GuestHandshake {
    pub fn verify(&self, session: &MicroVmSessionId, nonce: &[u8], manifest: &str) -> Result<()> {
        if self.version != PROTOCOL_VERSION
            || nonce.len() != HOST_NONCE_BYTES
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

fn invalid_frame() -> Error {
    Error::MicroVmRefused {
        stage: MicroVmStage::Stream,
        reason: MicroVmRefusal::InvalidGuestProtocol,
    }
}
