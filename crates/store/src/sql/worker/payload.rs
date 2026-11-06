use std::fmt::{self, Debug, Write};

use super::SQL_WRITER_BATCH_BYTE_LIMIT;

const UNMEASURABLE_PAYLOAD_BYTES: usize = SQL_WRITER_BATCH_BYTE_LIMIT;

#[derive(Default)]
struct ByteCounter {
    bytes: usize,
}

impl Write for ByteCounter {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        self.bytes = self.bytes.saturating_add(text.len());
        Ok(())
    }
}

pub(crate) fn payload_bytes_of<T: Debug + ?Sized>(payload: &T) -> usize {
    let mut counter = ByteCounter::default();
    match write!(counter, "{payload:?}") {
        Ok(()) => counter.bytes,
        Err(fmt::Error) => UNMEASURABLE_PAYLOAD_BYTES,
    }
}

pub(super) fn captured_environment_bytes<F>(_work: &F) -> usize {
    std::mem::size_of::<F>()
}
