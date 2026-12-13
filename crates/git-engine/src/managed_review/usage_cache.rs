use super::*;
use std::os::unix::{ffi::OsStrExt, fs::MetadataExt};

#[cfg(debug_assertions)]
thread_local! {
    static SNAPSHOT_STAT_COUNT: Cell<usize> = const { Cell::new(0) };
}

#[cfg(debug_assertions)]
pub(super) fn stat_count() -> usize {
    SNAPSHOT_STAT_COUNT.with(Cell::get)
}

#[derive(PartialEq, Eq)]
struct Stamp {
    device: u64,
    inode: u64,
    modified: (i64, i64),
    changed: (i64, i64),
    bytes: u64,
}

impl Stamp {
    fn read(path: &Path, directory: bool) -> Result<Self> {
        #[cfg(debug_assertions)]
        SNAPSHOT_STAT_COUNT.with(|count| count.set(count.get() + 1));
        let info = record_stat(|| std::fs::symlink_metadata(path)).map_err(storage)?;
        if (directory && !info.is_dir()) || (!directory && !info.is_file()) {
            return Err(refused(Rejection::UnsafeDirectory));
        }
        Ok(Self {
            device: info.dev(),
            inode: info.ino(),
            modified: (info.mtime(), info.mtime_nsec()),
            changed: (info.ctime(), info.ctime_nsec()),
            bytes: info.len(),
        })
    }
}

#[derive(PartialEq, Eq)]
struct ObjectStamps {
    objects: Stamp,
    pack: Stamp,
    fanout: BTreeMap<PathBuf, Stamp>,
    pack_files: BTreeMap<PathBuf, Stamp>,
}

pub(super) struct RecordedUsage {
    bytes: u64,
    stamps: ObjectStamps,
    root: PathBuf,
}

type UsageRecords = BTreeMap<PathBuf, Arc<RecordedUsage>>;
pub(super) const MAX_ROOT_USAGE_RECORDS: usize = MAX_SANDBOX_REPOSITORIES + MAX_ACTIVE_PREPARATIONS;
const MAX_USAGE_RECORDS: usize = MAX_ROOT_USAGE_RECORDS * MAX_SANDBOX_REPOSITORIES * 2;

static USAGE: OnceLock<Mutex<UsageRecords>> = OnceLock::new();

fn records() -> &'static Mutex<UsageRecords> {
    USAGE.get_or_init(|| Mutex::new(BTreeMap::new()))
}

fn snapshot(path: &Path) -> Result<ObjectStamps> {
    let objects = path.join("objects");
    let pack = objects.join("pack");
    let objects_stamp = Stamp::read(&objects, true)?;
    let pack_stamp = Stamp::read(&pack, true)?;
    let mut fanout = BTreeMap::new();
    for entry in std::fs::read_dir(&objects).map_err(storage)? {
        let entry = entry.map_err(storage)?;
        let name = entry.file_name();
        let bytes = name.as_bytes();
        if bytes.len() == LOOSE_PREFIX_BYTES
            && bytes.iter().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(byte))
        {
            fanout.insert(entry.path(), Stamp::read(&entry.path(), true)?);
        }
    }
    let mut pack_files = BTreeMap::new();
    for entry in std::fs::read_dir(&pack).map_err(storage)? {
        let entry = entry.map_err(storage)?;
        pack_files.insert(entry.path(), Stamp::read(&entry.path(), false)?);
    }
    Ok(ObjectStamps { objects: objects_stamp, pack: pack_stamp, fanout, pack_files })
}

pub(super) fn recorded_bytes(path: &Path) -> Result<Option<u64>> {
    Ok(records().lock().map_err(storage)?.get(path).map(|record| record.bytes))
}

pub(super) fn measure(
    root: &ManagedReviewRoot,
    path: &Path,
    directory: &OwnedFd,
    limit_bytes: u64,
) -> Result<Arc<RecordedUsage>> {
    let before = snapshot(path)?;
    let bytes = usage(directory)?.bytes;
    if bytes > limit_bytes {
        records().lock().map_err(storage)?.remove(path);
        return Err(budget(Budget::DiskBytes));
    }
    if snapshot(path)? != before {
        return Err(refused(Rejection::StorageUnavailable));
    }
    let mut records = records().lock().map_err(storage)?;
    if !records.contains_key(path) {
        let root_records = records.values().filter(|record| record.root == root.path).count();
        if root_records >= MAX_ROOT_USAGE_RECORDS {
            let oldest = records
                .iter()
                .find(|(_, record)| record.root == root.path)
                .map(|(candidate, _)| candidate)
                .cloned()
                .ok_or_else(|| refused(Rejection::StorageUnavailable))?;
            records.remove(&oldest).ok_or_else(|| refused(Rejection::StorageUnavailable))?;
        }
    }
    let record = Arc::new(RecordedUsage { bytes, stamps: before, root: root.path.clone() });
    if records.len() >= MAX_USAGE_RECORDS && !records.contains_key(path) {
        let mut stale = Vec::new();
        for (candidate, cached) in records.iter() {
            if !cached.root.try_exists().map_err(storage)? {
                stale.push(candidate.clone());
            }
        }
        for candidate in stale {
            records.remove(&candidate);
        }
    }
    if records.len() < MAX_USAGE_RECORDS || records.contains_key(path) {
        records.insert(path.to_owned(), Arc::clone(&record));
    }
    Ok(record)
}

pub(super) fn check(
    root: &ManagedReviewRoot,
    path: &Path,
    directory: &OwnedFd,
    limit_bytes: u64,
) -> Result<()> {
    let cached = records().lock().map_err(storage)?.get(path).cloned();
    let record = match cached {
        Some(record) if snapshot(path)? == record.stamps => record,
        _ => measure(root, path, directory, limit_bytes)?,
    };
    if record.bytes > limit_bytes {
        return Err(budget(Budget::DiskBytes));
    }
    Ok(())
}

pub(super) fn invalidate(path: &Path) -> Result<()> {
    records().lock().map_err(storage)?.remove(path);
    Ok(())
}

#[cfg(test)]
pub(super) fn is_recorded(path: &Path) -> Result<bool> {
    Ok(records().lock().map_err(storage)?.contains_key(path))
}
