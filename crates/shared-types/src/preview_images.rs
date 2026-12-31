use serde::{Deserialize, Serialize};

use crate::guest_artifact::valid_digest;

pub const MAX_PREVIEW_IMAGE_REFERENCE_BYTES: usize = 256;
pub const MAX_PREVIEW_IMAGE_BLOBS: usize = 128;
pub const MAX_PREVIEW_IMAGE_BLOB_BYTES: u64 = 4 * 1024 * 1024 * 1024;
pub const MAX_PREVIEW_IMAGES_BYTES: u64 = 8 * 1024 * 1024 * 1024;
pub const PREVIEW_IMAGE_CACHE_BYTES: u64 = 16 * 1024 * 1024 * 1024;
pub const MAX_PREVIEW_SERVICE_DISK_BYTES: u64 = 8 * 1024 * 1024 * 1024;
pub const PREVIEW_SERVICE_DISK_CACHE_BYTES: u64 = 16 * 1024 * 1024 * 1024;

const DIGEST_PREFIX: &str = "sha256:";
const DOCKER_HUB: &str = "docker.io";
const DOCKER_HUB_ALIASES: [&str; 3] = [DOCKER_HUB, "index.docker.io", "registry-1.docker.io"];
const DOCKER_HUB_API: &str = "registry-1.docker.io";
const DOCKER_HUB_LIBRARY: &str = "library";
const DEFAULT_TAG: &str = "latest";
const LOCAL_NAME: &str = "localhost";
const MAX_TAG_BYTES: usize = 128;
const MAX_HOST_BYTES: usize = 253;
const BYTES_PER_MEGABYTE: u64 = 1024 * 1024;
const SHORT_DIGEST_CHARS: usize = 12;
const KNOWN_REGISTRIES: [(&str, &[&str]); 6] = [
    (
        DOCKER_HUB,
        &[
            DOCKER_HUB_API,
            "auth.docker.io",
            "production.cloudflare.docker.com",
            "docker-images-prod.6aa30f8b08e16409b46e0173d6de2f56.r2.cloudflarestorage.com",
        ],
    ),
    ("ghcr.io", &["ghcr.io", "pkg-containers.githubusercontent.com"]),
    ("quay.io", &["quay.io", "cdn01.quay.io", "cdn02.quay.io", "cdn03.quay.io"]),
    ("gcr.io", &["gcr.io", "storage.googleapis.com"]),
    ("public.ecr.aws", &["public.ecr.aws", "d5l0dvt14r5h8.cloudfront.net"]),
    ("mcr.microsoft.com", &["mcr.microsoft.com", "*.data.mcr.microsoft.com"]),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewImageReference {
    pub registry: String,
    pub repository: String,
    pub tag: String,
    pub digest: Option<String>,
}

fn host_label(label: &str) -> bool {
    !label.is_empty()
        && !label.starts_with('-')
        && !label.ends_with('-')
        && label.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

pub fn preview_registry_host(host: &str) -> bool {
    host.len() <= MAX_HOST_BYTES
        && host.contains('.')
        && host.split('.').all(host_label)
        && host.rsplit('.').next().is_some_and(|last| last.bytes().any(|b| b.is_ascii_alphabetic()))
        && !host.bytes().any(|byte| byte.is_ascii_uppercase())
}

fn repository_component(component: &str) -> bool {
    component.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && component
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(&b))
}

fn tag_name(tag: &str) -> bool {
    tag.len() <= MAX_TAG_BYTES
        && tag.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
        && tag.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
}

impl PreviewImageReference {
    pub fn parse(value: &str) -> Option<Self> {
        if value.is_empty() || value.len() > MAX_PREVIEW_IMAGE_REFERENCE_BYTES {
            return None;
        }
        let (name, digest) = match value.split_once('@') {
            Some((name, digest)) => {
                let digest = digest.strip_prefix(DIGEST_PREFIX).filter(|hex| valid_digest(hex))?;
                (name, Some(digest.to_owned()))
            }
            None => (value, None),
        };
        let (registry, path) = match name.split_once('/') {
            Some((first, rest)) if first.contains(['.', ':']) || first == LOCAL_NAME => {
                (first, rest)
            }
            _ => (DOCKER_HUB, name),
        };
        let (path, tag) = match path.rsplit_once(':') {
            Some((path, tag)) if !tag.contains('/') => (path, tag),
            _ => (path, DEFAULT_TAG),
        };
        let registry = if DOCKER_HUB_ALIASES.contains(&registry) { DOCKER_HUB } else { registry };
        if !preview_registry_host(registry)
            || !path.split('/').all(repository_component)
            || !tag_name(tag)
        {
            return None;
        }
        let repository = if registry == DOCKER_HUB && !path.contains('/') {
            format!("{DOCKER_HUB_LIBRARY}/{path}")
        } else {
            path.to_owned()
        };
        Some(Self { registry: registry.to_owned(), repository, tag: tag.to_owned(), digest })
    }

    pub fn api_host(&self) -> &str {
        if self.registry == DOCKER_HUB { DOCKER_HUB_API } else { &self.registry }
    }

    pub fn registry_hosts(&self) -> Vec<String> {
        KNOWN_REGISTRIES.iter().find(|(registry, _)| *registry == self.registry).map_or_else(
            || vec![self.registry.clone()],
            |(_, hosts)| hosts.iter().map(|host| (*host).to_owned()).collect(),
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PreviewImageBlob {
    pub digest: String,
    pub bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PreviewImagePin {
    pub image: String,
    pub architecture: String,
    pub digest: String,
    pub manifest: PreviewImageBlob,
    pub config: PreviewImageBlob,
    pub layers: Vec<PreviewImageBlob>,
}

impl PreviewImagePin {
    pub fn blobs(&self) -> impl Iterator<Item = &PreviewImageBlob> {
        [&self.manifest, &self.config].into_iter().chain(&self.layers)
    }

    pub fn bytes(&self) -> u64 {
        self.blobs().fold(0, |total, blob| total.saturating_add(blob.bytes))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewImageStatus {
    pub image: String,
    pub services: Vec<String>,
    pub digest: Option<String>,
    pub bytes: Option<u64>,
    pub present: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewImagesState {
    pub approval_sha256: String,
    pub architecture: String,
    pub hosts: Vec<String>,
    pub approved: bool,
    pub images: Vec<PreviewImageStatus>,
}

impl PreviewImagesState {
    pub fn complete(&self) -> bool {
        self.images.iter().all(|image| image.present)
    }

    pub fn summary(&self) -> Vec<String> {
        let mut lines: Vec<String> = self
            .images
            .iter()
            .map(|status| {
                let state = match (status.present, &status.digest, status.bytes) {
                    (true, Some(digest), Some(bytes)) => format!(
                        "downloaded, {}, {} MB",
                        digest.chars().take(SHORT_DIGEST_CHARS).collect::<String>(),
                        bytes.div_ceil(BYTES_PER_MEGABYTE)
                    ),
                    _ => "not downloaded".to_owned(),
                };
                format!("Image {} ({}): {state}", status.image, status.services.join(", "))
            })
            .collect();
        let approval = if self.approved { "approved" } else { "not approved" };
        lines.push(format!("Registry hosts ({approval}): {}", self.hosts.join(", ")));
        lines
    }
}
