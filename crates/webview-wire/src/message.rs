use std::num::NonZeroU16;

use serde::{Deserialize, Serialize};
use shared_errors::{Error, Result, WebviewWireRejection};

use crate::input::{
    KeyValue, PageButton, PageCursor, PageModifiers, PagePoint, PageScrollDelta, PressCount,
};
use crate::limits::{
    BYTES_PER_PIXEL, FRAME_SLOT_COUNT, MAX_FRAME_HEIGHT, MAX_FRAME_SLOT_BYTES, MAX_FRAME_WIDTH,
    PROTOCOL_VERSION,
};
use crate::page::{PageEvent, PageNavigation, PageRoute, PageSize, PageUnavailable};
use crate::script::{PageRunScript, PageScript, PageScriptMessage};

fn overflow() -> Error {
    Error::WebviewWire { reason: WebviewWireRejection::FrameSizeOverflow }
}

fn stride_too_small() -> Error {
    Error::WebviewWire { reason: WebviewWireRejection::FrameStrideTooSmall }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "u8")]
pub struct SlotId(u8);

impl SlotId {
    pub fn get(self) -> u8 {
        self.0
    }

    pub fn offset(self) -> u64 {
        u64::from(self.0) * MAX_FRAME_SLOT_BYTES
    }
}

impl TryFrom<u8> for SlotId {
    type Error = Error;

    fn try_from(slot: u8) -> Result<Self> {
        if slot < FRAME_SLOT_COUNT {
            Ok(Self(slot))
        } else {
            Err(Error::WebviewWire { reason: WebviewWireRejection::SlotOutOfRange { slot } })
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
struct RawFrameDescriptor {
    slot: u8,
    width: u32,
    height: u32,
    stride: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "RawFrameDescriptor")]
pub struct FrameDescriptor {
    slot: SlotId,
    width: u32,
    height: u32,
    stride: u32,
}

impl FrameDescriptor {
    pub fn checked(slot: SlotId, width: u32, height: u32, stride: u32) -> Result<Self> {
        if width == 0 || height == 0 || width > MAX_FRAME_WIDTH || height > MAX_FRAME_HEIGHT {
            return Err(overflow());
        }
        let row_bytes = width.checked_mul(BYTES_PER_PIXEL).ok_or_else(overflow)?;
        if stride < row_bytes {
            return Err(stride_too_small());
        }
        let total_bytes = u64::from(stride).checked_mul(u64::from(height)).ok_or_else(overflow)?;
        if total_bytes > MAX_FRAME_SLOT_BYTES {
            return Err(overflow());
        }
        Ok(Self { slot, width, height, stride })
    }

    pub fn slot(&self) -> SlotId {
        self.slot
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn stride(&self) -> u32 {
        self.stride
    }

    pub fn byte_len(&self) -> u64 {
        u64::from(self.stride) * u64::from(self.height)
    }
}

impl TryFrom<RawFrameDescriptor> for FrameDescriptor {
    type Error = Error;

    fn try_from(raw: RawFrameDescriptor) -> Result<Self> {
        Self::checked(SlotId::try_from(raw.slot)?, raw.width, raw.height, raw.stride)
    }
}

pub fn accept_hello(theirs: u16) -> Result<()> {
    if theirs == PROTOCOL_VERSION {
        Ok(())
    } else {
        Err(Error::WebviewWire {
            reason: WebviewWireRejection::VersionMismatch { ours: PROTOCOL_VERSION, theirs },
        })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum AppToHelper {
    Hello {
        version: u16,
    },
    Open {
        port: NonZeroU16,
        route: PageRoute,
        size: PageSize,
        #[serde(default)]
        script: Option<PageScript>,
    },
    Load {
        route: PageRoute,
    },
    Navigate {
        navigation: PageNavigation,
    },
    Place {
        size: PageSize,
    },
    Hide,
    Taken {
        slot: SlotId,
    },
    RunScript {
        source: PageRunScript,
    },
    PointerEnter {
        at: PagePoint,
        modifiers: PageModifiers,
    },
    PointerLeave,
    PointerMove {
        at: PagePoint,
        modifiers: PageModifiers,
    },
    PointerButton {
        down: bool,
        button: PageButton,
        at: PagePoint,
        modifiers: PageModifiers,
        presses: PressCount,
    },
    Scroll {
        at: PagePoint,
        delta: PageScrollDelta,
        modifiers: PageModifiers,
    },
    KeyDown {
        key: KeyValue,
        modifiers: PageModifiers,
    },
    KeyUp {
        key: KeyValue,
        modifiers: PageModifiers,
    },
    FocusIn,
    FocusOut,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum HelperToApp {
    Hello { version: u16 },
    Page { event: PageEvent },
    Unavailable { reason: PageUnavailable },
    Frame { frame: FrameDescriptor },
    Cursor { cursor: PageCursor },
    Script { message: PageScriptMessage },
}
