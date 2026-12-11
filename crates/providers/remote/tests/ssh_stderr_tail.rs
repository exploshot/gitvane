use providers_remote::SshStderrTail;

const LIMIT: usize = 16;
const CHUNK_BYTES: usize = 5;
const CHUNKS: usize = 10;

#[test]
fn retained_bytes_never_exceed_the_limit_and_keep_the_newest_output() {
    let mut tail = SshStderrTail::default();
    let mut all = Vec::new();
    for index in 0..CHUNKS {
        let chunk = vec![b'a' + u8::try_from(index).unwrap(); CHUNK_BYTES];
        all.extend_from_slice(&chunk);
        tail.retain(&chunk, LIMIT);
        assert!(tail.bytes.len() <= LIMIT);
    }
    assert_eq!(all.len(), CHUNK_BYTES * CHUNKS);
    assert_eq!(tail.bytes, all[all.len() - LIMIT..]);
    assert!(tail.truncated);
}

#[test]
fn output_within_the_limit_is_kept_whole_and_not_marked_truncated() {
    let mut tail = SshStderrTail::default();
    tail.retain(b"abc", LIMIT);
    tail.retain(b"def", LIMIT);
    assert_eq!(tail.bytes, b"abcdef");
    assert!(!tail.truncated);
}
