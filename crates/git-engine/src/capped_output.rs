use std::io::{self, Read};

const OUTPUT_READ_BUFFER_BYTES: usize = 8 * 1024;

pub(crate) fn read_capped_output(
    mut input: impl Read,
    limit: usize,
) -> io::Result<(Vec<u8>, bool)> {
    let mut bytes = Vec::new();
    let mut buffer = [0; OUTPUT_READ_BUFFER_BYTES];
    let mut exceeded = false;
    loop {
        let read = input.read(&mut buffer)?;
        if read == 0 {
            return Ok((bytes, exceeded));
        }
        let remaining = limit.saturating_sub(bytes.len());
        let retained = read.min(remaining);
        bytes.extend_from_slice(&buffer[..retained]);
        exceeded |= retained < read;
    }
}
