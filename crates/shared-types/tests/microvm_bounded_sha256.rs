use shared_types::microvm::read_bounded_sha256;
use std::io::{self, Cursor, Read};

const CONTENT: &[u8] = b"abc";
const CONTENT_BYTES: u64 = CONTENT.len() as u64;
const SHORT_BYTES: usize = CONTENT.len() - 1;
const LARGER_LIMIT: u64 = CONTENT_BYTES + 1;
const DIGEST_HEX: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

struct Unreadable;

impl Read for Unreadable {
    fn read(&mut self, _buffer: &mut [u8]) -> io::Result<usize> {
        Err(io::ErrorKind::PermissionDenied.into())
    }
}

#[test]
fn exact_and_non_exact_bounds_preserve_count_and_digest() {
    let exact =
        read_bounded_sha256(&mut Cursor::new(CONTENT), CONTENT_BYTES, CONTENT_BYTES).unwrap();
    assert_eq!(exact.bytes, CONTENT_BYTES);
    assert_eq!(exact.hex_digest(), DIGEST_HEX);

    let non_exact =
        read_bounded_sha256(&mut Cursor::new(CONTENT), CONTENT_BYTES, LARGER_LIMIT).unwrap();
    assert_eq!(non_exact.bytes, CONTENT_BYTES);
    assert_eq!(non_exact.digest, exact.digest);
    assert_ne!(non_exact.hex_digest(), "0".repeat(DIGEST_HEX.len()));
}

#[test]
fn bounded_reader_rejects_zero_short_and_oversized_content() {
    assert!(read_bounded_sha256(&mut Cursor::new(CONTENT), 0, CONTENT_BYTES).is_err());
    assert!(
        read_bounded_sha256(
            &mut Cursor::new(&CONTENT[..SHORT_BYTES]),
            CONTENT_BYTES,
            CONTENT_BYTES
        )
        .is_err()
    );
    assert!(
        read_bounded_sha256(&mut Cursor::new(CONTENT), CONTENT_BYTES - 1, CONTENT_BYTES - 1)
            .is_err()
    );
    assert!(read_bounded_sha256(&mut Cursor::new(CONTENT), CONTENT_BYTES, u64::MAX).is_err());
}

#[test]
fn bounded_reader_preserves_read_errors() {
    let error = read_bounded_sha256(&mut Unreadable, CONTENT_BYTES, CONTENT_BYTES).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
}
