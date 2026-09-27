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
        let info = std::fs::symlink_metadata(path).map_err(storage)?;
        if info.file_type().is_symlink() {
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

struct RecordedUsage {
    bytes: u64,
    stamps: BTreeMap<PathBuf, Stamp>,
}

static USAGE: OnceLock<Mutex<BTreeMap<PathBuf, RecordedUsage>>> = OnceLock::new();

fn records() -> &'static Mutex<BTreeMap<PathBuf, RecordedUsage>> {
    USAGE.get_or_init(|| Mutex::new(BTreeMap::new()))
}

fn snapshot(path: &Path) -> Result<BTreeMap<PathBuf, Stamp>> {
    let mut stamps = BTreeMap::new();
    let mut pending = vec![(path.to_owned(), 0)];
    let mut entries = 0;
    while let Some((directory, depth)) = pending.pop() {
        if depth > MAX_DIRECTORY_DEPTH {
            return Err(budget(Budget::TreeDepth));
        }
        stamps.insert(directory.clone(), Stamp::read(&directory)?);
        for entry in std::fs::read_dir(&directory).map_err(storage)? {
            let entry = entry.map_err(storage)?;
            entries += 1;
            if entries > MAX_DIRECTORY_ENTRIES {
                return Err(budget(Budget::TreeEntries));
            }
            let entry_path = entry.path();
            if entry.file_type().map_err(storage)?.is_dir() {
                pending.push((entry_path, depth + 1));
            } else {
                stamps.insert(entry_path.clone(), Stamp::read(&entry_path)?);
            }
        }
    }
    Ok(stamps)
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
            let mut unchanged = true;
            for (entry, stamp) in &record.stamps {
                match Stamp::read(entry) {
                    Ok(current) if current == *stamp => {}
                    Ok(_) => {
                        unchanged = false;
                        break;
                    }
                    Err(error) => return Err(error),
                }
            }
            if unchanged {
                if record.bytes > MAX_REPOSITORY_BYTES {
                    return Err(budget(Budget::DiskBytes));
                }
                return Ok(());
            }
        }
    }
    measure(path, directory)
}
