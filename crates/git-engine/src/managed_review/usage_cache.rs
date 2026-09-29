use super::*;
use std::os::unix::{ffi::OsStrExt, fs::MetadataExt};
use std::sync::Weak;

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
    owner: Weak<OwnedFd>,
}

type UsageRecords = BTreeMap<PathBuf, Arc<RecordedUsage>>;
const MAX_ROOT_USAGE_RECORDS: usize = MAX_SANDBOX_REPOSITORIES + MAX_ACTIVE_PREPARATIONS;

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

pub(super) fn measure(
    root: &ManagedReviewRoot,
    path: &Path,
    directory: &OwnedFd,
) -> Result<Arc<RecordedUsage>> {
    let before = snapshot(path)?;
    let bytes = usage(directory)?.bytes;
    if bytes > MAX_REPOSITORY_BYTES {
        records().lock().map_err(storage)?.remove(path);
        return Err(budget(Budget::DiskBytes));
    }
    if snapshot(path)? != before {
        return Err(refused(Rejection::StorageUnavailable));
    }
    let mut records = records().lock().map_err(storage)?;
    records.retain(|_, record| record.owner.strong_count() > 0);
    if !records.contains_key(path) {
        let root_records =
            records.keys().filter(|candidate| candidate.starts_with(&root.path)).count();
        if root_records >= MAX_ROOT_USAGE_RECORDS {
            let oldest = records
                .keys()
                .find(|candidate| candidate.starts_with(&root.path))
                .cloned()
                .ok_or_else(|| refused(Rejection::StorageUnavailable))?;
            records.remove(&oldest).ok_or_else(|| refused(Rejection::StorageUnavailable))?;
        }
    }
    let record =
        Arc::new(RecordedUsage { bytes, stamps: before, owner: Arc::downgrade(&root.directory) });
    records.insert(path.to_owned(), Arc::clone(&record));
    Ok(record)
}

pub(super) fn check(root: &ManagedReviewRoot, path: &Path, directory: &OwnedFd) -> Result<()> {
    let cached = records().lock().map_err(storage)?.get(path).cloned();
    let record = match cached {
        Some(record) if record.owner.strong_count() > 0 && snapshot(path)? == record.stamps => {
            record
        }
        _ => measure(root, path, directory)?,
    };
    if record.bytes > MAX_REPOSITORY_BYTES {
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
