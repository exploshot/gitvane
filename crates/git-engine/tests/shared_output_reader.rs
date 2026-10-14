use std::io::{self, Read};

const READ_CHUNK_BYTES: usize = 2;
const EXACT_OUTPUT_LIMIT: usize = 6;
const LATE_EXCESS_OUTPUT_LIMIT: usize = 4;
const READER_FAILURE_OUTPUT_LIMIT: usize = 4;

struct ChunkedReader {
    bytes: &'static [u8],
    position: usize,
    chunk_bytes: usize,
    fail_after_bytes: bool,
}

impl ChunkedReader {
    fn new(bytes: &'static [u8], fail_after_bytes: bool) -> Self {
        Self { bytes, position: 0, chunk_bytes: READ_CHUNK_BYTES, fail_after_bytes }
    }
}

impl Read for ChunkedReader {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.position == self.bytes.len() && self.fail_after_bytes {
            return Err(io::Error::from(io::ErrorKind::BrokenPipe));
        }
        let remaining = self.bytes.len() - self.position;
        let read = remaining.min(buffer.len()).min(self.chunk_bytes);
        buffer[..read].copy_from_slice(&self.bytes[self.position..self.position + read]);
        self.position += read;
        Ok(read)
    }
}

#[test]
fn shared_reader_retains_exact_limit_and_reaches_eof() {
    let mut reader = ChunkedReader::new(b"abcdef", false);

    let (output, exceeded) =
        crate::git_environment::read_capped_output(&mut reader, EXACT_OUTPUT_LIMIT).unwrap();

    assert_eq!(output, b"abcdef");
    assert!(!exceeded);
    assert_eq!(reader.position, reader.bytes.len());
}

#[test]
fn shared_reader_detects_late_excess_and_drains_to_eof() {
    let mut reader = ChunkedReader::new(b"abcdef", false);

    let (output, exceeded) =
        crate::git_environment::read_capped_output(&mut reader, LATE_EXCESS_OUTPUT_LIMIT).unwrap();

    assert_eq!(output, b"abcd");
    assert!(exceeded);
    assert_eq!(reader.position, reader.bytes.len());
}

#[test]
fn shared_reader_preserves_io_errors_after_draining_available_bytes() {
    let mut reader = ChunkedReader::new(b"abc", true);

    let error =
        crate::git_environment::read_capped_output(&mut reader, READER_FAILURE_OUTPUT_LIMIT)
            .unwrap_err();

    assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
    assert_eq!(reader.position, reader.bytes.len());
}
