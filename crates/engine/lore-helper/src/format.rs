use std::fs::File;
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};

use engine_lore_wire::refused;
use shared_errors::{Error, LoreRefusal, Result};

const CONTROL_DIRECTORIES: [&str; 2] = [".lore", ".urc"];
const CONFIG: &str = "config.toml";
const MAX_CONFIG_BYTES: u64 = 64 * 1024;
const VFS_TABLE: &str = "vfs";
const VFS_TYPE: &str = "vfs_type";
const NO_VFS: &str = "None";
const INDEX: &str = "index";
const BUCKET_PREFIX: &str = "index_";
const LEVEL_MARKER: &str = "level";
const LEVEL_MAGIC: [u8; 4] = *b"LVNO";
const LEVEL_VERSION: u32 = 1;
const WORD_BYTES: usize = 4;
const HEADER_BYTES: usize = 16;
const COUNT_AT: usize = 8;

struct Store {
    folder: &'static str,
    version_file: Option<&'static str>,
    versions: [u32; 2],
    entry_bytes: u64,
}

const STORES: [Store; 2] = [
    Store { folder: "immutable", version_file: None, versions: [4, 5], entry_bytes: 96 },
    Store { folder: "mutable", version_file: Some("version"), versions: [2, 3], entry_bytes: 80 },
];

pub(crate) fn require_known(root: &Path) -> Result<()> {
    let control = control_directory(root)?;
    require_plain_folder(&control.join(CONFIG))?;
    STORES.iter().try_for_each(|store| store.require_known(&control.join(store.folder)))?;
    engine_lore::history(root, None, 1, &|| Ok(())).map(|_| ())
}

pub(crate) fn control_directory(root: &Path) -> Result<PathBuf> {
    CONTROL_DIRECTORIES
        .iter()
        .map(|name| root.join(name))
        .find(|folder| folder.is_dir())
        .ok_or_else(|| refused(LoreRefusal::Unreadable, "there is no Lore directory"))
}

fn require_plain_folder(config: &Path) -> Result<()> {
    let mut text = String::new();
    match File::open(config) {
        Ok(file) => file.take(MAX_CONFIG_BYTES).read_to_string(&mut text).map_err(unreadable)?,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(unreadable(error)),
    };
    let table: toml::Table = text.parse().map_err(unreadable)?;
    match table.get(VFS_TABLE).and_then(|vfs| vfs.get(VFS_TYPE)) {
        None => Ok(()),
        Some(kind) if kind.as_str() == Some(NO_VFS) => Ok(()),
        Some(_) => Err(refused(LoreRefusal::VirtualFolder, "see config.toml")),
    }
}

impl Store {
    fn require_known(&self, folder: &Path) -> Result<()> {
        if let Some(name) = self.version_file {
            let path = folder.join(name);
            let version = word(&head(&path)?, 0, &path)?;
            self.require_version(version, &path)?;
        }
        for group in entries(&folder.join(INDEX))? {
            for file in entries(&group)? {
                let Some(name) = file.file_name().and_then(|name| name.to_str()) else { continue };
                if name == LEVEL_MARKER {
                    require_level(&file)?;
                } else if is_bucket(name) {
                    self.require_bucket(&file)?;
                }
            }
        }
        Ok(())
    }

    fn require_bucket(&self, path: &Path) -> Result<()> {
        let head = head(path)?;
        self.require_version(word(&head, 0, path)?, path)?;
        let count = u64::from(word(&head, COUNT_AT, path)?);
        let size = std::fs::metadata(path).map_err(unreadable)?.len();
        let held = size
            .checked_sub(HEADER_BYTES as u64)
            .map(|bytes| bytes / (WORD_BYTES as u64 + self.entry_bytes));
        if held == Some(count) {
            return Ok(());
        }
        Err(refused(LoreRefusal::Unreadable, format!("{} is damaged", path.display())))
    }

    fn require_version(&self, version: u32, path: &Path) -> Result<()> {
        if self.versions.contains(&version) {
            return Ok(());
        }
        Err(unknown(path, format!("version {version}")))
    }
}

fn require_level(path: &Path) -> Result<()> {
    let head = head(path)?;
    if head.starts_with(&LEVEL_MAGIC) && word(&head, WORD_BYTES, path)? == LEVEL_VERSION {
        return Ok(());
    }
    Err(unknown(path, "another level marker".to_owned()))
}

fn is_bucket(name: &str) -> bool {
    name.strip_prefix(BUCKET_PREFIX).is_some_and(|number| {
        number.len() == 2 && number.bytes().all(|digit| digit.is_ascii_hexdigit())
    })
}

fn entries(folder: &Path) -> Result<Vec<PathBuf>> {
    let listed = match std::fs::read_dir(folder) {
        Ok(listed) => listed,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(unreadable(error)),
    };
    listed.map(|entry| Ok(entry.map_err(unreadable)?.path())).collect()
}

fn head(path: &Path) -> Result<Vec<u8>> {
    let mut head = Vec::new();
    File::open(path)
        .and_then(|file| file.take(HEADER_BYTES as u64).read_to_end(&mut head))
        .map_err(|error| unknown(path, error.to_string()))?;
    Ok(head)
}

fn word(head: &[u8], at: usize, path: &Path) -> Result<u32> {
    head.get(at..)
        .and_then(<[u8]>::first_chunk::<WORD_BYTES>)
        .map(|bytes| u32::from_le_bytes(*bytes))
        .ok_or_else(|| unknown(path, "it ends early".to_owned()))
}

fn unknown(path: &Path, found: String) -> Error {
    refused(LoreRefusal::UnknownFormat, format!("{}: {found}", path.display()))
}

fn unreadable(error: impl std::fmt::Display) -> Error {
    refused(LoreRefusal::Unreadable, error.to_string())
}
