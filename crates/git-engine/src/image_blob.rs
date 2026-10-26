use std::fs::File;
use std::io::Read;
use std::path::{Component, Path};

use git2::{ObjectType, Oid};
use rustix::fs::{FileType, Mode, OFlags, fstat, open, openat};
use rustix::io::Errno;
use shared_errors::Error;
use shared_types::ImageBlobRead;

use crate::repository::{git_err, open_repository};
use crate::validation::{validated_diff_path, validated_oid};

pub const MAX_IMAGE_BLOB_BYTES: usize = 4 * 1024 * 1024;

pub(crate) fn is_image_path(path: &[u8]) -> bool {
    let extension = path
        .iter()
        .rposition(|byte| *byte == b'.')
        .filter(|dot| path.iter().rposition(|byte| *byte == b'/').is_none_or(|slash| *dot > slash));
    extension.is_some_and(|dot| {
        [b"png".as_slice(), b"jpg", b"jpeg", b"gif", b"webp", b"bmp", b"ico", b"svg"]
            .iter()
            .any(|allowed| path[dot + 1..].eq_ignore_ascii_case(allowed))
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
    } else if std::str::from_utf8(bytes).ok().is_some_and(is_svg) {
        Some("image/svg+xml")
    } else {
        None
    }
}

fn is_svg(text: &str) -> bool {
    let mut remaining = text.trim_start_matches('\u{feff}').trim_start();
    loop {
        if let Some(rest) = remaining.strip_prefix("<?xml") {
            let Some(end) = rest.find("?>") else {
                return false;
            };
            remaining = rest[end + 2..].trim_start();
        } else if let Some(rest) = remaining.strip_prefix("<!--") {
            let Some(end) = rest.find("-->") else {
                return false;
            };
            remaining = rest[end + 3..].trim_start();
        } else if let Some(rest) = remaining.strip_prefix("<!DOCTYPE") {
            let Some(after) = after_doctype(rest) else {
                return false;
            };
            remaining = after.trim_start();
        } else {
            break;
        }
    }
    remaining.strip_prefix("<svg").is_some_and(|rest| {
        rest.starts_with(char::is_whitespace) || rest.starts_with('>') || rest.starts_with('/')
    })
}

fn after_doctype(text: &str) -> Option<&str> {
    let mut depth = 0usize;
    let mut quote = None;
    for (index, byte) in text.bytes().enumerate() {
        if let Some(current) = quote {
            if byte == current {
                quote = None;
            }
            continue;
        }
        match byte {
            b'\'' | b'"' => quote = Some(byte),
            b'[' => depth += 1,
            b']' => depth = depth.checked_sub(1)?,
            b'>' if depth == 0 => return text.get(index + 1..),
            _ => {}
        }
    }
    None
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
    Ok(image_blob_read(blob.content()))
}

pub fn read_workdir_image(
    repo_path: &str,
    path: &str,
    expected_hash: &str,
) -> Result<ImageBlobRead, Error> {
    let expected = validated_oid(expected_hash)?;
    let relative = validated_diff_path(path)?;
    if relative
        .components()
        .any(|component| component.as_os_str().as_encoded_bytes().eq_ignore_ascii_case(b".git"))
    {
        return Err(Error::GitDirectoryAccessRefused { path: path.to_string() });
    }
    let repo = open_repository(repo_path)?;
    let root = repo.workdir().ok_or_else(|| Error::Validation {
        reason: "repository has no working directory".to_string(),
    })?;
    if !root.is_absolute() {
        return Err(Error::Validation { reason: "repository root is not absolute".to_string() });
    }
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let mut directory = open(Path::new("/"), flags, Mode::empty())
        .map_err(|error| image_open_error(path, error))?;
    for component in root.components() {
        if component == Component::RootDir {
            continue;
        }
        let Component::Normal(name) = component else {
            return Err(Error::Validation { reason: "invalid repository root".to_string() });
        };
        directory = openat(&directory, name, flags, Mode::empty())
            .map_err(|error| image_open_error(path, error))?;
    }
    let mut components = relative.components().peekable();
    let mut file = None;
    while let Some(component) = components.next() {
        let Component::Normal(name) = component else {
            return Err(Error::Validation { reason: "invalid image path".to_string() });
        };
        if components.peek().is_some() {
            directory = openat(&directory, name, flags, Mode::empty())
                .map_err(|error| image_open_error(path, error))?;
        } else {
            file = Some(
                openat(
                    &directory,
                    name,
                    OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
                    Mode::empty(),
                )
                .map_err(|error| image_open_error(path, error))?,
            );
        }
    }
    let descriptor =
        file.ok_or_else(|| Error::Validation { reason: "invalid image path".to_string() })?;
    let metadata = fstat(&descriptor).map_err(|error| image_open_error(path, error))?;
    if !FileType::from_raw_mode(metadata.st_mode).is_file() {
        return Err(Error::NonRegularFileAccessRefused { path: path.to_string() });
    }
    let size = u64::try_from(metadata.st_size)
        .map_err(|_| Error::Validation { reason: "image size is invalid".to_string() })?;
    if size > MAX_IMAGE_BLOB_BYTES as u64 {
        return Ok(ImageBlobRead::TooLarge { size });
    }
    let mut bytes = Vec::new();
    File::from(descriptor).take(MAX_IMAGE_BLOB_BYTES as u64 + 1).read_to_end(&mut bytes).map_err(
        |error| Error::Repo {
            operation: "read_workdir_image",
            path: Some(Path::new(path).to_path_buf()),
            detail: error.to_string(),
        },
    )?;
    if bytes.len() > MAX_IMAGE_BLOB_BYTES {
        return Ok(ImageBlobRead::TooLarge { size: bytes.len() as u64 });
    }
    let actual = Oid::hash_object(ObjectType::Blob, &bytes)
        .map_err(|error| git_err("hash_workdir_image", error))?;
    if actual != expected {
        return Ok(ImageBlobRead::Stale);
    }
    Ok(image_blob_read(&bytes))
}

fn image_open_error(path: &str, error: Errno) -> Error {
    match error {
        Errno::LOOP | Errno::NOTDIR | Errno::NOENT => {
            Error::WorkdirFileReplaced { path: path.to_string() }
        }
        _ => Error::Repo {
            operation: "open_workdir_image",
            path: Some(Path::new(path).to_path_buf()),
            detail: error.to_string(),
        },
    }
}

fn image_blob_read(bytes: &[u8]) -> ImageBlobRead {
    let size = bytes.len();
    if size > MAX_IMAGE_BLOB_BYTES {
        return ImageBlobRead::TooLarge { size: size as u64 };
    }
    let Some(mime_type) = image_mime(bytes) else {
        return ImageBlobRead::Unsupported { size: size as u64 };
    };
    ImageBlobRead::Ready {
        mime_type: mime_type.to_string(),
        bytes: bytes.to_vec(),
        size: size as u64,
    }
}
