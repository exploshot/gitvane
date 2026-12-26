use shared_errors::{Error, Result};
use std::ffi::{OsStr, OsString};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};

const DIRECTORY_NAME: &str = ".keychain-stand-in";
const PROGRAM_NAME: &str = "security";
const PRIVATE_MODE: u32 = 0o700;
// see NGG-4447: Claude Code then keeps its sign-in in its own profile
const SCRIPT: &str = r#"#!/bin/sh
if [ "$1" = -i ]; then cat >/dev/null; exit 44; fi
case "$1 $*" in
show-keychain-info*|*'Claude Code'*) exit 44 ;;
esac
exec /usr/bin/security "$@"
"#;

pub fn path_with_keychain_stand_in(profile: &Path, path: &OsStr) -> Result<OsString> {
    let directory = keychain_stand_in(profile)?;
    std::env::join_paths(std::iter::once(directory).chain(std::env::split_paths(path)))
        .map_err(refused)
}

pub fn keychain_stand_in(profile: &Path) -> Result<PathBuf> {
    let root = profile.parent().ok_or(Error::ModelProviderLoginUnavailable)?;
    let directory = root.join(DIRECTORY_NAME);
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(PRIVATE_MODE)
        .create(&directory)
        .map_err(refused)?;
    let program = directory.join(PROGRAM_NAME);
    match std::fs::read(&program) {
        Ok(found) if found == SCRIPT.as_bytes() => return Ok(directory),
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(refused(error)),
    }
    let mut file = tempfile::NamedTempFile::new_in(&directory).map_err(refused)?;
    file.write_all(SCRIPT.as_bytes()).map_err(refused)?;
    file.as_file()
        .set_permissions(std::fs::Permissions::from_mode(PRIVATE_MODE))
        .map_err(refused)?;
    file.into_temp_path().persist(&program).map_err(refused)?;
    Ok(directory)
}

fn refused(error: impl std::fmt::Display) -> Error {
    Error::ModelProviderLoginRejected { detail: error.to_string() }
}
