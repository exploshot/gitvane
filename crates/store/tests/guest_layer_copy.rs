include!("../src/guest_layer_cache.rs");

#[test]
fn growing_verified_source_is_rejected_before_install() {
    let root = tempfile::tempdir().expect("root");
    let source = root.path().join("source");
    let moved = root.path().join("moved");
    let replacement = root.path().join("replacement");
    let digest = format!("{:x}", Sha256::digest(b"pinned"));
    std::fs::write(&source, b"pinned").expect("source");
    let mut input = File::open(&source).expect("input");
    verify_open_file(&mut input, &digest, b"pinned".len() as u64).expect("verified source");
    std::fs::rename(&source, &moved).expect("move source");
    std::fs::write(&source, b"replaced").expect("replace source path");
    std::fs::OpenOptions::new()
        .append(true)
        .open(&moved)
        .expect("grow original")
        .write_all(b"extra")
        .expect("append");
    let mut output = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&replacement)
        .expect("output");
    let result = copy_pinned_verified(&mut input, &mut output, &digest, b"pinned".len() as u64);
    assert!(matches!(
        result,
        Err(Error::MicroVmRefused { reason: MicroVmRefusal::InvalidGuestDigest, .. })
    ));
    assert!(output.metadata().expect("output metadata").len() <= b"pinned".len() as u64);
    assert_eq!(std::fs::read(&source).expect("replacement source"), b"replaced");
}
