use super::*;
use std::os::unix::fs::MetadataExt;

#[derive(PartialEq, Eq)]
struct Stamp {
    device: u64,
    inode: u64,
    modified: (i64, i64),
    changed: (i64, i64),
    bytes: u64,
}

impl Stamp {
    fn read(path: &Path) -> Result<Self> {
        let info = record_stat(|| std::fs::symlink_metadata(path)).map_err(storage)?;
        if !info.is_dir() {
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
struct ObjectDirectoryStamps {
    objects: Stamp,
    pack: Stamp,
}

struct RecordedUsage {
    bytes: u64,
    stamps: ObjectDirectoryStamps,
}

static USAGE: OnceLock<Mutex<BTreeMap<PathBuf, RecordedUsage>>> = OnceLock::new();

fn records() -> &'static Mutex<BTreeMap<PathBuf, RecordedUsage>> {
    USAGE.get_or_init(|| Mutex::new(BTreeMap::new()))
}

fn snapshot(path: &Path) -> Result<ObjectDirectoryStamps> {
    let objects = path.join("objects");
    Ok(ObjectDirectoryStamps {
        objects: Stamp::read(&objects)?,
        pack: Stamp::read(&objects.join("pack"))?,
    })
}

pub(super) fn measure(path: &Path, directory: &OwnedFd) -> Result<()> {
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
    if !records.contains_key(path) && records.len() >= MAX_SANDBOX_REPOSITORIES {
        records.pop_first();
    }
    records.insert(path.to_owned(), RecordedUsage { bytes, stamps: before });
    Ok(())
}

pub(super) fn check(path: &Path, directory: &OwnedFd) -> Result<()> {
    {
        let records = records().lock().map_err(storage)?;
        if let Some(record) = records.get(path) {
            if snapshot(path)? == record.stamps {
                if record.bytes > MAX_REPOSITORY_BYTES {
                    return Err(budget(Budget::DiskBytes));
                }
                return Ok(());
            }
        }
    }
    measure(path, directory)
}
