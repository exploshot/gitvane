use std::io::Cursor;

use image::{ImageFormat, ImageReader, Limits};
use percent_encoding::percent_decode_str;
use shared_errors::{Error, Result};
use shared_types::provider::ProviderKind;

use crate::contract::identity::{Deployment, RepositoryIdentity};
use crate::github::{GithubAdapter, borrow_path};
use crate::image_download::MAX_URL_BYTES;
use crate::transport::{MAX_RESPONSE_BYTES, is_cloud_github_api};
use crate::wire;

const GITHUB: &str = "https://github.com/";
const MAX_DIMENSION: u32 = 8_192;
const MAX_ALLOCATION: u64 = 64 * 1024 * 1024;
const MAX_EDGE: u32 = 1_280;
const INVALID_IMAGE: &str = "GitHub image is not a supported or decodable image";
const UNSUPPORTED_SCOPE: &str = "GitHub image requests are limited to the GitHub cloud API origin";
const IMAGE_TASK_FAILED: &str = "GitHub image decoding did not complete";

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct BlobImage {
    owner: String,
    repository: String,
    reference: String,
    path: String,
}

impl BlobImage {
    pub fn parse(uri: &str, head_branch: Option<&str>) -> Option<Self> {
        if uri.len() > MAX_URL_BYTES {
            return None;
        }
        let mut segments = uri.strip_prefix(GITHUB)?.split(['?', '#']).next()?.splitn(4, '/');
        let owner = segments.next()?;
        let repository = segments.next()?;
        if segments.next()? != "blob"
            || ![owner, repository].iter().all(|part| {
                !matches!(*part, "" | "." | "..")
                    && part.bytes().all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
            })
        {
            return None;
        }
        let tail = segments.next()?;
        let (raw_ref, raw_path) = tail.split_once('/')?;
        let reference = percent_decode_str(raw_ref).decode_utf8().ok()?;
        let path = percent_decode_str(raw_path).decode_utf8().ok()?;
        if [&reference, &path].iter().any(|value| {
            value.contains(['\\', '%'])
                || value.chars().any(char::is_control)
                || value.split('/').any(|part| matches!(part, "" | "." | ".."))
        }) {
            return None;
        }
        let (reference, path) = if let Some(branch) = head_branch
            && !reference.contains('/')
            && let Some(suffix) =
                branch.strip_prefix(reference.as_ref()).and_then(|rest| rest.strip_prefix('/'))
            && let Some(file) = path.strip_prefix(suffix).and_then(|rest| rest.strip_prefix('/'))
        {
            (branch, file)
        } else {
            (reference.as_ref(), path.as_ref())
        };
        Some(Self {
            owner: owner.to_owned(),
            repository: repository.to_owned(),
            reference: reference.to_owned(),
            path: path.to_owned(),
        })
    }
}

impl GithubAdapter {
    pub async fn description_image(
        &self,
        repository: &RepositoryIdentity,
        image: &BlobImage,
    ) -> Result<Vec<u8>> {
        let instance = self.scope().instance();
        if self.scope() != repository.scope()
            || instance.deployment() != Deployment::Cloud
            || !is_cloud_github_api(instance.origin())
        {
            return Err(wire::invalid(UNSUPPORTED_SCOPE));
        }
        let (owner, name) = repository.locator().require_flat()?;
        let bytes = if image.owner.eq_ignore_ascii_case(owner)
            && image.repository.eq_ignore_ascii_case(name)
        {
            let mut path = self.repository_path(repository).await?;
            path.push("contents".to_owned());
            path.extend(image.path.split('/').map(str::to_owned));
            self.client().github_file(&borrow_path(&path), &image.reference).await?
        } else {
            let mut path = vec![image.owner.as_str(), image.repository.as_str()];
            path.extend(image.reference.split('/'));
            path.extend(image.path.split('/'));
            self.client().public_github_file(&path).await?
        };
        tokio::task::spawn_blocking(move || normalize(&bytes)).await.map_err(|error| {
            Error::Provider {
                provider: ProviderKind::GitHub.label().to_owned(),
                detail: format!("{IMAGE_TASK_FAILED}: {error}"),
            }
        })?
    }
}

fn normalize(bytes: &[u8]) -> Result<Vec<u8>> {
    if bytes.len() > MAX_RESPONSE_BYTES {
        return Err(wire::invalid(INVALID_IMAGE));
    }
    let format = image::guess_format(bytes).map_err(undecodable)?;
    if !matches!(
        format,
        ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::Gif | ImageFormat::WebP
    ) {
        return Err(wire::invalid(INVALID_IMAGE));
    }
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_DIMENSION);
    limits.max_image_height = Some(MAX_DIMENSION);
    limits.max_alloc = Some(MAX_ALLOCATION);
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    reader.limits(limits);
    let image = reader.decode().map_err(undecodable)?;
    let image = if image.width().max(image.height()) > MAX_EDGE {
        image.thumbnail(MAX_EDGE, MAX_EDGE)
    } else {
        image
    };
    let mut png = Cursor::new(Vec::new());
    image.write_to(&mut png, ImageFormat::Png).map_err(undecodable)?;
    Ok(png.into_inner())
}

fn undecodable(error: image::ImageError) -> Error {
    wire::invalid(&format!("{INVALID_IMAGE}: {error}"))
}
