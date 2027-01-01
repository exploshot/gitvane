use std::path::{Path, PathBuf};
use std::sync::OnceLock;

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

const MISSING: &str = "missing";
const NOT_EXECUTABLE: &str = "not executable";
const EXECUTABLE_UNKNOWN: &str = "running executable is unavailable";
const ALREADY_CONFIGURED: &str = "running executable was already configured";
#[cfg(unix)]
const EXECUTABLE_PERMISSION_MASK: u32 = 0o111;
static OWN_EXECUTABLE: OnceLock<PathBuf> = OnceLock::new();

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SidecarUnavailable {
    pub path: PathBuf,
    pub reason: &'static str,
}

pub fn configure_own_executable(executable: PathBuf) -> Result<(), SidecarUnavailable> {
    let resolved = std::fs::canonicalize(&executable)
        .map_err(|_| SidecarUnavailable { path: executable, reason: EXECUTABLE_UNKNOWN })?;
    OWN_EXECUTABLE
        .set(resolved)
        .map_err(|path| SidecarUnavailable { path, reason: ALREADY_CONFIGURED })
}

pub fn sidecar(name: &str) -> Result<PathBuf, SidecarUnavailable> {
    let executable = match OWN_EXECUTABLE.get() {
        Some(path) => path.clone(),
        None => std::env::current_exe().map_err(|_| SidecarUnavailable {
            path: PathBuf::from(name),
            reason: EXECUTABLE_UNKNOWN,
        })?,
    };
    sidecar_of(&executable, name)
}

pub fn sidecar_of(executable: &Path, name: &str) -> Result<PathBuf, SidecarUnavailable> {
    let unknown =
        || SidecarUnavailable { path: executable.to_path_buf(), reason: EXECUTABLE_UNKNOWN };
    if !executable.is_absolute() {
        return Err(unknown());
    }
    let resolved = std::fs::canonicalize(executable).map_err(|_| unknown())?;
    let folder = resolved.parent().ok_or_else(unknown)?;
    let path = folder.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    let metadata = std::fs::symlink_metadata(&path)
        .map_err(|_| SidecarUnavailable { path: path.clone(), reason: MISSING })?;
    if !metadata.is_file() {
        return Err(SidecarUnavailable { path, reason: MISSING });
    }
    #[cfg(unix)]
    if metadata.permissions().mode() & EXECUTABLE_PERMISSION_MASK == 0 {
        return Err(SidecarUnavailable { path, reason: NOT_EXECUTABLE });
    }
    Ok(path)
}
