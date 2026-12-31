// Document's wire shape gained fields, so a stale helper or
// app from before must fail the handshake instead of misreading the frame.
pub const PROTOCOL_VERSION: u16 = 3;

pub const MESSAGE_LENGTH_PREFIX_BYTES: usize = size_of::<u32>();
// Covers a MAX_SCRIPT_MESSAGE_UTF16_UNITS page message escaped worst case
// (control chars, 6 bytes each) plus envelope.
pub const MAX_MESSAGE_BYTES: usize = 512 * 1024;

pub const FRAME_SLOT_COUNT: u8 = 2;
pub const MAX_FRAME_WIDTH: u32 = 5120;
pub const MAX_FRAME_HEIGHT: u32 = 2880;
pub const BYTES_PER_PIXEL: u32 = 4;
pub const MAX_FRAME_SLOT_BYTES: u64 = 59 * 1024 * 1024;
pub const FRAME_MEMORY_BYTES: u64 = MAX_FRAME_SLOT_BYTES * FRAME_SLOT_COUNT as u64;

pub const MAX_ROUTE_BYTES: usize = 2 * 1024;
pub const SCALE_UNIT: u32 = 1000;
pub const MIN_PAGE_SCALE: u32 = SCALE_UNIT / 4;
pub const MAX_PAGE_SCALE: u32 = SCALE_UNIT * 8;

pub const MAX_POINTER_COORDINATE: f64 = 1_000_000.0;
pub const MAX_SCROLL_DELTA: f64 = 1_000_000.0;
pub const MAX_PRESS_COUNT: u32 = 15;
pub const MAX_KEYVAL: u32 = 0x0110_FFFF;

pub const MAX_SCRIPT_SOURCE_BYTES: usize = 64 * 1024;
pub const MAX_RUN_SCRIPT_BYTES: usize = 32 * 1024;
pub const MAX_SCRIPT_CHANNEL_BYTES: usize = 64;
pub const MAX_SCRIPT_MESSAGE_UTF16_UNITS: usize = 64 * 1024;
