pub(crate) fn is_blob_mode(mode: i32) -> bool {
    mode == i32::from(git2::FileMode::Blob) || mode == i32::from(git2::FileMode::BlobExecutable)
}

#[cfg(test)]
#[path = "../tests/unit/mode_evidence.rs"]
mod tests;
