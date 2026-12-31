use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use shared_errors::Error;
use shared_types::{DiffBlob, SoundBlobRead};

use crate::uasset::{BlobContent, blob_content};

pub const MAX_SOUND_BLOB_BYTES: usize = 16 * 1024 * 1024;
pub const SOUND_EXTENSIONS: [&str; 4] = ["wav", "flac", "ogg", "mp3"];

pub fn is_sound_path(path: &[u8]) -> bool {
    crate::image_blob::path_has_extension(path, &SOUND_EXTENSIONS.map(str::as_bytes))
}

pub fn read_sound_blob(repo_path: &str, source: &DiffBlob) -> Result<SoundBlobRead, Error> {
    Ok(match blob_content(repo_path, source, MAX_SOUND_BLOB_BYTES)? {
        BlobContent::Bytes(bytes) => SoundBlobRead::Ready { bytes_base64: STANDARD.encode(bytes) },
        BlobContent::Refused(refusal) => SoundBlobRead::Refused { refusal },
    })
}
