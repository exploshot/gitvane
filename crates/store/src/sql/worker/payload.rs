use std::fmt::{self, Debug, Write};

use shared_errors::Result;

use crate::sql::error::sql_failure;

const PAYLOAD_MEASURE_OPERATION: &str = "measure_writer_payload";
const PAYLOAD_MEASURE_SUBJECT: &str = "sql_writer";
const PAYLOAD_MEASURE_FAILURE: &str = "payload formatting failed while sizing a batched write";

#[derive(Clone, Copy)]
pub(crate) struct PayloadBytes(usize);

impl PayloadBytes {
    pub(crate) const fn measured(length: usize) -> Self {
        Self(length)
    }

    pub(super) fn with_environment<F>(self, _work: &F) -> usize {
        self.0.saturating_add(std::mem::size_of::<F>())
    }
}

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

pub(crate) fn payload_bytes_of<T: Debug + ?Sized>(payload: &T) -> Result<PayloadBytes> {
    let mut counter = ByteCounter::default();
    write!(counter, "{payload:?}").map_err(|_| {
        sql_failure(
            PAYLOAD_MEASURE_OPERATION,
            PAYLOAD_MEASURE_SUBJECT,
            PAYLOAD_MEASURE_FAILURE.to_owned(),
        )
    })?;
    Ok(PayloadBytes(counter.bytes))
}
