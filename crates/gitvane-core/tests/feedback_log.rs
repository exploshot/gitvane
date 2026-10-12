use gitvane_core::feedback_log::RollingSubscriber;

const LOG_FILE: &str = "gitvane.log";
const ROLLED_FILE: &str = "gitvane.log.1";
const MAX_LOG_FILE_BYTES: usize = 1024 * 1024;

#[test]
fn oversized_existing_log_is_capped_before_it_rolls() {
    let directory = tempfile::tempdir().unwrap();
    let cases = [(LOG_FILE, "current-newest\n"), (ROLLED_FILE, "rolled-newest\n")];
    assert!(cases.len() >= 2);
    for (name, suffix) in cases {
        let path = directory.path().join(name);
        let contents = format!("{}{}", "line\n".repeat(MAX_LOG_FILE_BYTES / 5 * 2 + 1), suffix);
        assert!(contents.len() > MAX_LOG_FILE_BYTES);
        std::fs::write(&path, contents).unwrap();
    }

    let subscriber = RollingSubscriber::open(directory.path()).unwrap();
    for (name, suffix) in cases {
        let contents = std::fs::read_to_string(directory.path().join(name)).unwrap();
        assert!(contents.len() <= MAX_LOG_FILE_BYTES);
        assert!(contents.starts_with("line\n") || contents.starts_with(suffix));
        assert!(contents.ends_with(suffix));
    }

    tracing::subscriber::with_default(subscriber, || tracing::info!("next entry"));

    let current = directory.path().join(LOG_FILE);
    let rolled = directory.path().join(ROLLED_FILE);
    assert!(std::fs::metadata(&rolled).unwrap().len() <= MAX_LOG_FILE_BYTES as u64);
    assert!(std::fs::metadata(&current).unwrap().len() < MAX_LOG_FILE_BYTES as u64);
}
