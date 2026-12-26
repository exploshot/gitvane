use super::*;
use shared_errors::TerminalError;

pub const SHELL_PACKET_BYTES: usize = 16 * 1024;
pub const SHELL_READY_TIMEOUT: Duration = Duration::from_secs(10);
const SHELL_PACKET_HEADER_BYTES: usize = 5;
const SHELL_HOST_DATA: u8 = 1;
const SHELL_HOST_RESIZE: u8 = 2;
const SHELL_GUEST_READY: u8 = 1;
const SHELL_GUEST_OUTPUT: u8 = 2;
const SHELL_GUEST_EXIT: u8 = 3;
const SHELL_GUEST_REFUSED: u8 = 4;
const SHELL_GUEST_ENDED: u8 = 5;
const SHELL_REFUSED_BUSY: u8 = 1;
const SHELL_REFUSED_NO_RUN: u8 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VmShellSize {
    pub rows: u16,
    pub columns: u16,
}

impl VmShellSize {
    pub(super) fn payload(self) -> [u8; 4] {
        let [rows_high, rows_low] = self.rows.to_be_bytes();
        let [columns_high, columns_low] = self.columns.to_be_bytes();
        [rows_high, rows_low, columns_high, columns_low]
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VmShellEvent {
    Output(Vec<u8>),
    Exited(i32),
    RunEnded,
}

fn shell_refusal(reason: TerminalError) -> Error {
    Error::Terminal { reason }
}

fn invalid_packet() -> Error {
    refused(MicroVmStage::Stream, MicroVmRefusal::InvalidGuestProtocol)
}

fn read_packet(reader: &mut dyn Read) -> io::Result<Option<(u8, Vec<u8>)>> {
    let mut header = [0; SHELL_PACKET_HEADER_BYTES];
    reader.read_exact(&mut header)?;
    let [kind, first, second, third, fourth] = header;
    let Ok(length) = usize::try_from(u32::from_be_bytes([first, second, third, fourth])) else {
        return Ok(None);
    };
    if length > SHELL_PACKET_BYTES {
        return Ok(None);
    }
    let mut payload = vec![0; length];
    reader.read_exact(&mut payload)?;
    Ok(Some((kind, payload)))
}

pub struct VmShell {
    pub output: VmShellOutput,
    pub input: VmShellInput,
}

impl VmShell {
    pub fn attach(
        stream: Box<dyn VmStream>,
        id: &MicroVmSessionId,
        timeout: Duration,
    ) -> Result<Self> {
        let unsupported = || shell_refusal(TerminalError::NoGuestImageSupport);
        let descriptor =
            guest_stream_fd(stream.as_ref()).ok_or_else(|| failed(MicroVmStage::Stream, id))?;
        let mut reader = DeadlineVmReader { descriptor, deadline: Instant::now() + timeout };
        let unanswered = |error: io::Error| match error.kind() {
            io::ErrorKind::UnexpectedEof | io::ErrorKind::ConnectionReset => unsupported(),
            _ => shell_refusal(TerminalError::GuestShellFailed),
        };
        let (kind, payload) =
            read_packet(&mut reader).map_err(unanswered)?.ok_or_else(invalid_packet)?;
        match (kind, payload.as_slice()) {
            (SHELL_GUEST_READY, []) => {}
            (SHELL_GUEST_REFUSED, [SHELL_REFUSED_BUSY]) => {
                return Err(shell_refusal(TerminalError::ShellBusy));
            }
            (SHELL_GUEST_REFUSED, [SHELL_REFUSED_NO_RUN]) => {
                return Err(shell_refusal(TerminalError::RunNotReady));
            }
            (SHELL_GUEST_REFUSED, [_]) => {
                return Err(shell_refusal(TerminalError::GuestShellFailed));
            }
            _ => return Err(invalid_packet()),
        }
        clear_idle_read_timeout(stream.as_ref(), id, MicroVmStage::Stream)?;
        let broken = |_| failed(MicroVmStage::Stream, id);
        let writer = stream.try_clone_stream().map_err(broken)?;
        let closer = stream.try_clone_stream().map_err(broken)?;
        Ok(Self {
            output: VmShellOutput { stream },
            input: VmShellInput { writer: Mutex::new(writer), closer: Mutex::new(closer) },
        })
    }
}

pub struct VmShellOutput {
    stream: Box<dyn VmStream>,
}

impl VmShellOutput {
    pub fn next_event(&mut self) -> Result<VmShellEvent> {
        let ended = || shell_refusal(TerminalError::Ended);
        let (kind, payload) =
            read_packet(&mut self.stream).map_err(|_| ended())?.ok_or_else(invalid_packet)?;
        match kind {
            SHELL_GUEST_OUTPUT => Ok(VmShellEvent::Output(payload)),
            SHELL_GUEST_EXIT => {
                let code = <[u8; 4]>::try_from(payload).map_err(|_| invalid_packet())?;
                Ok(VmShellEvent::Exited(i32::from_be_bytes(code)))
            }
            SHELL_GUEST_ENDED if payload.is_empty() => Ok(VmShellEvent::RunEnded),
            _ => Err(invalid_packet()),
        }
    }
}

pub struct VmShellInput {
    writer: Mutex<Box<dyn VmStream>>,
    closer: Mutex<Box<dyn VmStream>>,
}

impl VmShellInput {
    pub fn send(&self, bytes: &[u8]) -> Result<()> {
        bytes
            .chunks(SHELL_PACKET_BYTES)
            .try_for_each(|chunk| self.write_packet(SHELL_HOST_DATA, chunk))
    }

    pub fn resize(&self, size: VmShellSize) -> Result<()> {
        self.write_packet(SHELL_HOST_RESIZE, &size.payload())
    }

    pub fn close(&self) -> Result<()> {
        let ended = || shell_refusal(TerminalError::Ended);
        self.closer.lock().map_err(|_| ended())?.shutdown_stream().map_err(|_| ended())
    }

    fn write_packet(&self, kind: u8, payload: &[u8]) -> Result<()> {
        let ended = || shell_refusal(TerminalError::Ended);
        let length = u32::try_from(payload.len()).map_err(|_| invalid_packet())?;
        let mut packet = Vec::with_capacity(SHELL_PACKET_HEADER_BYTES + payload.len());
        packet.push(kind);
        packet.extend_from_slice(&length.to_be_bytes());
        packet.extend_from_slice(payload);
        self.writer.lock().map_err(|_| ended())?.write_all(&packet).map_err(|_| ended())
    }
}
