use std::fs::File;
use std::os::unix::fs::FileExt;

use webview_wire::{FRAME_MEMORY_BYTES, FRAME_SLOT_COUNT, SlotId};

use crate::error::{Result, protocol_error, system_error};

pub struct FrameMemory(File);

impl FrameMemory {
    pub fn new(memory: File) -> Result<Self> {
        let metadata = memory.metadata().map_err(system_error("reading the frame memory"))?;
        if metadata.is_file() && metadata.len() == FRAME_MEMORY_BYTES {
            Ok(Self(memory))
        } else {
            Err(protocol_error("the frame memory has the wrong size"))
        }
    }

    pub fn write(&self, slot: SlotId, pixels: &[u8]) -> Result<()> {
        self.0.write_all_at(pixels, slot.offset()).map_err(system_error("writing the frame memory"))
    }
}

pub struct FramePacer {
    free: SlotId,
    lent: Option<SlotId>,
    waiting: bool,
}

impl FramePacer {
    pub fn new() -> Result<Self> {
        Ok(Self { free: SlotId::try_from(0)?, lent: None, waiting: false })
    }

    pub fn changed(&mut self) -> Result<Option<SlotId>> {
        self.waiting = true;
        self.lend()
    }

    pub fn taken(&mut self, slot: SlotId) -> Result<Option<SlotId>> {
        if self.lent != Some(slot) {
            return Err(protocol_error("the app returned a frame it does not have"));
        }
        self.lent = None;
        self.lend()
    }

    pub fn forget_change(&mut self) {
        self.waiting = false;
    }

    fn lend(&mut self) -> Result<Option<SlotId>> {
        if !self.waiting || self.lent.is_some() {
            return Ok(None);
        }
        let slot = self.free;
        self.free = SlotId::try_from((slot.get() + 1) % FRAME_SLOT_COUNT)?;
        self.lent = Some(slot);
        self.waiting = false;
        Ok(Some(slot))
    }
}
