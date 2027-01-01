use std::path::{Path, PathBuf};

use shared_errors::{Error, LoreRefusal};

use crate::Checkpoint;
use crate::read::{self, absent, array, refused, unreadable};
use crate::store::{Hash, Id, Store};

const CONTROL_DIRECTORIES: [&str; 2] = [".lore", ".urc"];
const CONFIG_FILE: &str = "config.toml";
const IDENTITY_KEY: &str = "identity";
const SERVER_KEY: &str = "remote_url";
const STORE_DIRECTORIES: [&str; 2] = ["immutable", "mutable"];
const SHARED_STORE_TABLES: [&str; 2] = ["shared_store_to_use", "global_store_to_use"];
const SHARED_STORE_SWITCHES: [&str; 2] = ["use_shared_store", "use_global_store"];
const ANCHOR_SALT: &str = "urc";
const ANCHOR_CURRENT: &str = "anchor-current";
const ANCHOR_STAGED: &str = "anchor-staged";
const ANCHOR_COMMITTING: &str = "anchor-committing";
const UNTYPED_KEY: u8 = 0;
const KEY_TYPE_BYTE: usize = 2;
const MAX_CONFIG_BYTES: u64 = 64 * 1024;
const ID_BYTES: u64 = 16;

pub(crate) struct Repository<'a> {
    pub(crate) store: Store<'a>,
    instance: Option<Id>,
}

fn id(path: &Path) -> Result<Option<Id>, Error> {
    read::file(path, ID_BYTES)?.map(|bytes| array(&bytes, 0)).transpose()
}

pub fn configured_author(root: &Path) -> Result<Option<String>, Error> {
    configured(root, IDENTITY_KEY)
}

pub fn configured_server(root: &Path) -> Result<Option<String>, Error> {
    configured(root, SERVER_KEY)
}

fn configured(root: &Path, key: &str) -> Result<Option<String>, Error> {
    let path = control_directory(root)?.join(CONFIG_FILE);
    let Some(config) = read::file(&path, MAX_CONFIG_BYTES)? else { return Ok(None) };
    let table = parsed(&config)?;
    let value = table.get(key).and_then(toml::Value::as_str).map(str::trim);
    Ok(value.filter(|value| !value.is_empty()).map(str::to_owned))
}

fn control_directory(root: &Path) -> Result<PathBuf, Error> {
    CONTROL_DIRECTORIES
        .iter()
        .map(|name| root.join(name))
        .find(|directory| directory.is_dir())
        .ok_or_else(|| unreadable("there is no Lore directory"))
}

fn parsed(config: &[u8]) -> Result<toml::Table, Error> {
    let text = std::str::from_utf8(config).map_err(|error| unreadable(error.to_string()))?;
    text.parse().map_err(|_| unreadable("config.toml is not TOML"))
}

fn uses_shared_store(config: &[u8]) -> Result<bool, Error> {
    let table = parsed(config)?;
    Ok(SHARED_STORE_TABLES.iter().filter_map(|name| table.get(*name)).any(|section| {
        SHARED_STORE_SWITCHES
            .iter()
            .any(|switch| section.get(*switch).and_then(toml::Value::as_bool) == Some(true))
    }))
}

impl<'a> Repository<'a> {
    pub(crate) fn open(root: &Path, checkpoint: Checkpoint<'a>) -> Result<Self, Error> {
        let control = control_directory(root)?;
        let partition =
            id(&control.join("id"))?.ok_or_else(|| unreadable("the repository has no id"))?;
        if let Some(config) = read::file(&control.join(CONFIG_FILE), MAX_CONFIG_BYTES)?
            && uses_shared_store(&config)?
        {
            return Err(refused(LoreRefusal::SharedStore, "see config.toml"));
        }
        if !STORE_DIRECTORIES.iter().all(|name| control.join(name).is_dir()) {
            return Err(absent("its local store is missing"));
        }
        let instance = id(&control.join("instance"))?;
        Ok(Self { store: Store::new(control, partition, checkpoint), instance })
    }

    pub(crate) fn current(&self) -> Result<Option<Hash>, Error> {
        self.anchor(ANCHOR_CURRENT)
    }

    pub(crate) fn staged(&self) -> Result<Option<Hash>, Error> {
        self.anchor(ANCHOR_STAGED)
    }

    pub(crate) fn committing(&self) -> Result<Option<Hash>, Error> {
        self.anchor(ANCHOR_COMMITTING)
    }

    fn anchor(&self, name: &str) -> Result<Option<Hash>, Error> {
        let instance =
            self.instance.ok_or_else(|| unreadable("the repository has no instance id"))?;
        let digits: String = instance.iter().map(|byte| format!("{byte:02x}")).collect();
        let mut key: Hash =
            *blake3::hash(format!("{ANCHOR_SALT}{name}{digits}").as_bytes()).as_bytes();
        key[KEY_TYPE_BYTE] = UNTYPED_KEY;
        Ok(self.store.value(&key)?.filter(|revision| *revision != Hash::default()))
    }
}
