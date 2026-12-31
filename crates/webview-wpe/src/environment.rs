use std::fs::{self, DirBuilder};
use std::io::ErrorKind;
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::{env, process};

use webview_wire::{
    HELPER_PRESERVED_VARIABLES, HELPER_PRIVATE_DIRECTORY_PREFIX, HELPER_RUNTIME_DIRECTORY_VARIABLE,
    PageUnavailable,
};

use crate::error::{Result, system_error};

const RUNTIME_DIRECTORY: &str = HELPER_RUNTIME_DIRECTORY_VARIABLE;
const DIRECTORY_PREFIX: &str = HELPER_PRIVATE_DIRECTORY_PREFIX;
const OWNER_ONLY: u32 = 0o700;
const PROCESS_DIRECTORY: &str = "/proc";
const OWN_PROCESS: &str = "self";
const PRIVATE_VARIABLES: [&str; 5] =
    ["HOME", "XDG_CACHE_HOME", "XDG_CONFIG_HOME", "XDG_DATA_HOME", RUNTIME_DIRECTORY];

pub struct PrivateDirectory(PathBuf);

impl PrivateDirectory {
    pub fn create() -> Result<Self> {
        let parent = env::var_os(RUNTIME_DIRECTORY)
            .map(PathBuf::from)
            .filter(|parent| parent.is_absolute())
            .ok_or(PageUnavailable::Policy)?;
        let processes = Path::new(PROCESS_DIRECTORY);
        let owner = fs::metadata(processes.join(OWN_PROCESS))
            .map_err(system_error("reading the own owner"))?
            .uid();
        if parent.is_dir() {
            remove_leftovers(&parent, processes, owner)?;
        }
        let path = parent.join(format!("{DIRECTORY_PREFIX}{}", process::id()));
        match fs::remove_dir_all(&path) {
            Err(error) if error.kind() != ErrorKind::NotFound => {
                return Err(system_error("removing a leftover directory")(error));
            }
            _ => {}
        }
        DirBuilder::new().mode(OWNER_ONLY).create(&path).map_err(|_| PageUnavailable::Policy)?;
        Ok(Self(path))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    pub fn replace_environment(&self) {
        for (name, _) in env::vars_os() {
            if !HELPER_PRESERVED_VARIABLES.iter().any(|kept| name == *kept) {
                unsafe { env::remove_var(name) };
            }
        }
        for name in PRIVATE_VARIABLES {
            unsafe { env::set_var(name, &self.0) };
        }
    }
}

impl Drop for PrivateDirectory {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.0) {
            eprintln!("gitvane-webview: the private directory stays: {error}");
        }
    }
}

pub fn remove_leftovers(parent: &Path, processes: &Path, owner: u32) -> Result<()> {
    let listing = system_error::<std::io::Error>("looking for leftover directories");
    for entry in fs::read_dir(parent).map_err(&listing)? {
        let entry = entry.map_err(&listing)?;
        let name = entry.file_name();
        let helper = name
            .to_str()
            .and_then(|name| name.strip_prefix(DIRECTORY_PREFIX))
            .filter(|id| id.parse::<u32>().is_ok());
        let Some(helper) = helper else {
            continue;
        };
        if processes.join(helper).try_exists().map_err(&listing)? {
            continue;
        }
        let metadata = match entry.metadata() {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            Err(error) => return Err(listing(error)),
        };
        if metadata.is_dir()
            && metadata.uid() == owner
            && let Err(error) = fs::remove_dir_all(entry.path())
        {
            eprintln!("gitvane-webview: a leftover directory stays: {error}");
        }
    }
    Ok(())
}
