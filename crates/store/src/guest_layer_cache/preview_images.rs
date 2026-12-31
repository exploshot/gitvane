use super::{
    CacheRoot, GuestLayerCache, OBJECT_DIRECTORY, invalid, unavailable, unwritable, valid_digest,
};
use rustix::fs::{OFlags, RenameFlags};
use serde::{Deserialize, Serialize};
use shared_errors::{Error, MicroVmRefusal, Result};
use shared_types::preview_images::{PREVIEW_IMAGE_CACHE_BYTES, PreviewImageBlob, PreviewImagePin};
use std::collections::{BTreeMap, HashSet};
use std::io::{Read, Write};
use std::path::Path;

const PREVIEW_INDEX_FILE: &str = "preview-images-v1.json";
const PREVIEW_INDEX_VERSION: u32 = 1;
const MAX_PREVIEW_INDEX_BYTES: u64 = 16 * 1024 * 1024;
const MAX_PREVIEW_RECORDS: usize = 64;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PreviewImageRecord {
    pub key: String,
    pub proposal_sha256: String,
    pub hosts: Vec<String>,
    pub refused: Vec<String>,
    pub pins: Vec<PreviewImagePin>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PreviewIndex {
    version: u32,
    records: Vec<PreviewImageRecord>,
}

fn digests(records: &[PreviewImageRecord]) -> impl Iterator<Item = &PreviewImageBlob> {
    records.iter().flat_map(|record| &record.pins).flat_map(PreviewImagePin::blobs)
}

fn cached_bytes(records: &[PreviewImageRecord]) -> u64 {
    let mut unique: BTreeMap<&str, u64> = BTreeMap::new();
    for blob in digests(records) {
        let held = unique.entry(&blob.digest).or_insert(blob.bytes);
        *held = blob.bytes.max(*held);
    }
    unique.values().fold(0, |total, bytes| total.saturating_add(*bytes))
}

impl GuestLayerCache {
    pub fn preview_images(&self, key: &str) -> Result<Option<PreviewImageRecord>> {
        let _lock = self.shared_lock()?;
        Ok(self.read_preview_index()?.into_iter().find(|record| record.key == key))
    }

    pub fn update_preview_images(
        &self,
        key: &str,
        change: impl FnOnce(&mut PreviewImageRecord),
    ) -> Result<()> {
        let _lock = self.exclusive_lock()?;
        let mut records = self.read_preview_index()?;
        let mut dropped: Vec<_> = digests(&records).map(|blob| blob.digest.clone()).collect();
        let mut record = match records.iter().position(|record| record.key == key) {
            Some(position) => records.remove(position),
            None => PreviewImageRecord { key: key.to_owned(), ..PreviewImageRecord::default() },
        };
        change(&mut record);
        records.push(record);
        while records.len() > 1
            && (records.len() > MAX_PREVIEW_RECORDS
                || cached_bytes(&records) > PREVIEW_IMAGE_CACHE_BYTES)
        {
            records.remove(0);
        }
        let kept = self.referenced_objects(&records)?;
        dropped.retain(|digest| !kept.contains(digest));
        dropped.sort();
        dropped.dedup();
        self.write_preview_index(records)?;
        for digest in dropped {
            self.remove_object(&digest)?;
            self.clear_idle_staging(&digest)?;
        }
        Ok(())
    }

    pub fn preview_blob_on_disk(&self, blob: &PreviewImageBlob) -> Result<bool> {
        let relative = Path::new(OBJECT_DIRECTORY).join(&blob.digest);
        if !valid_digest(&blob.digest) || !self.root.path_exists(&relative)? {
            return Ok(false);
        }
        let file = self.root.open(&relative, OFlags::RDONLY, false)?;
        Ok(file.metadata().map_err(|_| unavailable())?.len() == blob.bytes)
    }

    pub fn install_preview_blob(&self, blob: &PreviewImageBlob, source: &Path) -> Result<()> {
        let _lock = self.exclusive_lock()?;
        let relative = source.strip_prefix(&self.root.path).map_err(|_| invalid())?;
        let mut input = self.root.open(relative, OFlags::RDONLY, false)?;
        self.place_object(&blob.digest, blob.bytes, &mut input)
    }

    pub(super) fn preview_digests(&self) -> Result<HashSet<String>> {
        Ok(digests(&self.read_preview_index()?).map(|blob| blob.digest.clone()).collect())
    }

    pub(super) fn forget_preview_images(&self) -> Result<()> {
        if self.root.file_exists(Path::new(PREVIEW_INDEX_FILE))? {
            self.root.remove_file(Path::new(PREVIEW_INDEX_FILE))?;
        }
        Ok(())
    }

    fn referenced_objects(&self, records: &[PreviewImageRecord]) -> Result<HashSet<String>> {
        let index = self.read_index()?;
        Ok(digests(records)
            .map(|blob| blob.digest.clone())
            .chain(index.layers.into_iter().chain(index.active_user).map(|layer| layer.sha256))
            .collect())
    }

    fn remove_object(&self, digest: &str) -> Result<()> {
        match self.object_removal_lock(digest) {
            Ok(Some(_lock)) => self.root.remove_file(&Path::new(OBJECT_DIRECTORY).join(digest)),
            Ok(None)
            | Err(Error::MicroVmRefused { reason: MicroVmRefusal::GuestLayerInUse, .. }) => Ok(()),
            Err(error) => Err(error),
        }
    }

    fn read_preview_index(&self) -> Result<Vec<PreviewImageRecord>> {
        read_index_file(&self.root)
    }

    fn write_preview_index(&self, records: Vec<PreviewImageRecord>) -> Result<()> {
        let index = PreviewIndex { version: PREVIEW_INDEX_VERSION, records };
        let bytes = serde_json::to_vec(&index).map_err(|_| invalid())?;
        if bytes.len() as u64 > MAX_PREVIEW_INDEX_BYTES {
            return Err(invalid());
        }
        let (mut temporary, relative) = self.root.temporary_file(Path::new(""))?;
        temporary.write_all(&bytes).map_err(|_| unwritable())?;
        temporary.sync_all().map_err(|_| unwritable())?;
        self.root.rename(&relative, Path::new(PREVIEW_INDEX_FILE), RenameFlags::empty())
    }
}

fn read_index_file(root: &CacheRoot) -> Result<Vec<PreviewImageRecord>> {
    if !root.file_exists(Path::new(PREVIEW_INDEX_FILE))? {
        return Ok(Vec::new());
    }
    let file = root.open(Path::new(PREVIEW_INDEX_FILE), OFlags::RDONLY, false)?;
    let mut bytes = Vec::new();
    file.take(MAX_PREVIEW_INDEX_BYTES + 1).read_to_end(&mut bytes).map_err(|_| invalid())?;
    if bytes.len() as u64 > MAX_PREVIEW_INDEX_BYTES {
        return Err(invalid());
    }
    let index: PreviewIndex = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
    let readable = index.version == PREVIEW_INDEX_VERSION
        && index.records.len() <= MAX_PREVIEW_RECORDS
        && digests(&index.records).all(|blob| valid_digest(&blob.digest) && blob.bytes > 0);
    if !readable {
        return Err(invalid());
    }
    Ok(index.records)
}
