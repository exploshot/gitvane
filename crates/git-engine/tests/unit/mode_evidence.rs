use super::is_blob_mode;

#[test]
fn blob_mode_accepts_regular_and_executable_files_only() {
    assert!(is_blob_mode(i32::from(git2::FileMode::Blob)));
    assert!(is_blob_mode(i32::from(git2::FileMode::BlobExecutable)));
    assert!(!is_blob_mode(i32::from(git2::FileMode::Link)));
    assert!(!is_blob_mode(i32::from(git2::FileMode::Tree)));
}
