use git2::ObjectType;
use shared_errors::Error;
use shared_types::ImageBlobRead;

use crate::repository::{git_err, open_repository};
use crate::validation::validated_oid;

pub const MAX_IMAGE_BLOB_BYTES: usize = 4 * 1024 * 1024;

pub fn is_image_path(path: &str) -> bool {
    let extension = path.rsplit_once('.').map(|(_, extension)| extension);
    extension.is_some_and(|value| {
        ["png", "jpg", "jpeg", "gif", "webp", "bmp", "ico", "svg"]
            .iter()
            .any(|allowed| value.eq_ignore_ascii_case(allowed))
    })
}

fn image_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(b"\xff\xd8\xff") {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        Some("image/webp")
    } else if bytes.starts_with(b"BM") {
        Some("image/bmp")
    } else if bytes.starts_with(b"\0\0\x01\0") {
        Some("image/x-icon")
    } else if std::str::from_utf8(bytes).ok().is_some_and(|text| {
        let text = text.trim_start_matches('\u{feff}').trim_start();
        text.starts_with("<svg") || text.starts_with("<?xml") && text.contains("<svg")
    }) {
        Some("image/svg+xml")
    } else {
        None
    }
}

pub fn read_image_blob(repo_path: &str, oid: &str) -> Result<ImageBlobRead, Error> {
    let oid = validated_oid(oid)?;
    let repo = open_repository(repo_path)?;
    let odb = repo.odb().map_err(|error| git_err("image_blob_odb", error))?;
    let (size, kind) = odb.read_header(oid).map_err(|error| git_err("image_blob_header", error))?;
    if kind != ObjectType::Blob {
        return Err(Error::Validation {
            reason: "image preview object must be a blob".to_string(),
        });
    }
    if size > MAX_IMAGE_BLOB_BYTES {
        return Ok(ImageBlobRead::TooLarge { size: size as u64 });
    }
    let blob = repo.find_blob(oid).map_err(|error| git_err("image_blob_read", error))?;
    let bytes = blob.content();
    let Some(mime_type) = image_mime(bytes) else {
        return Ok(ImageBlobRead::Unsupported { size: size as u64 });
    };
    Ok(ImageBlobRead::Ready {
        mime_type: mime_type.to_string(),
        bytes: bytes.to_vec(),
        size: size as u64,
    })
}
