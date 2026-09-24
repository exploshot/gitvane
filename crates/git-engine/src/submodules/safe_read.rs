use std::io::Read;
use std::path::{Path, PathBuf};

use shared_errors::Error;

use crate::submodules::limits::READ_CHUNK_BYTES;

pub(super) const PATH_SEPARATOR: char = '/';
const CURRENT_COMPONENT: &str = ".";
const PARENT_COMPONENT: &str = "..";
const NUL_CHARACTER: char = '\0';

pub(super) enum Located {
    Opened(std::fs::File),
    Symlink,
    Absent,
    Refused,
    Unreadable,
}

pub(super) enum BoundedRead {
    Complete(Vec<u8>),
    TooLarge,
    Unreadable,
}

pub(super) fn safe_components(relative: &str) -> Option<Vec<&str>> {
    if relative.is_empty() || relative.starts_with(PATH_SEPARATOR) {
        return None;
    }
    let mut components = Vec::new();
    for component in relative.split(PATH_SEPARATOR) {
        if component.is_empty()
            || component == CURRENT_COMPONENT
            || component == PARENT_COMPONENT
            || component.contains(NUL_CHARACTER)
        {
            return None;
        }
        components.push(component);
    }
    Some(components)
}

pub(super) fn read_bounded(
    file: &std::fs::File,
    limit: u64,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<BoundedRead, Error> {
    match file.metadata() {
        Ok(metadata) if metadata.is_file() => {}
        Ok(_) | Err(_) => return Ok(BoundedRead::Unreadable),
    }
    let mut reader = file.take(limit.saturating_add(1));
    let mut bytes = Vec::new();
    let mut chunk = vec![0u8; READ_CHUNK_BYTES];
    loop {
        checkpoint()?;
        let read = match reader.read(&mut chunk) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return Ok(BoundedRead::Unreadable),
        };
        let Some(slice) = chunk.get(..read) else {
            return Ok(BoundedRead::Unreadable);
        };
        bytes.extend_from_slice(slice);
        if bytes.len() as u64 > limit {
            return Ok(BoundedRead::TooLarge);
        }
    }
    Ok(BoundedRead::Complete(bytes))
}

pub(super) struct Resolver {
    root: PathBuf,
    #[cfg(unix)]
    cached: Option<(String, std::os::fd::OwnedFd)>,
}

impl Resolver {
    #[cfg(unix)]
    pub(super) fn new(root: &Path) -> Self {
        Self { root: root.to_path_buf(), cached: None }
    }

    #[cfg(not(unix))]
    pub(super) fn new(root: &Path) -> Self {
        Self { root: root.to_path_buf() }
    }

    pub(super) fn root(&self) -> &Path {
        &self.root
    }

    #[cfg(unix)]
    pub(super) fn directory(&mut self, relative: &str) -> Located {
        if relative.is_empty() {
            return unix::root_directory(&self.root);
        }
        self.locate(relative)
    }

    #[cfg(unix)]
    pub(super) fn locate(&mut self, relative: &str) -> Located {
        unix::locate(&self.root, &mut self.cached, relative)
    }

    #[cfg(unix)]
    pub(super) fn locate_writable(&mut self, relative: &str) -> Located {
        unix::locate_writable(&self.root, relative)
    }

    #[cfg(not(unix))]
    pub(super) fn locate(&mut self, relative: &str) -> Located {
        if safe_components(relative).is_none() {
            return Located::Refused;
        }
        let absolute = self.root.join(relative);
        let metadata = match std::fs::symlink_metadata(&absolute) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Located::Absent,
            Err(_) => return Located::Unreadable,
        };
        if metadata.file_type().is_symlink() {
            return Located::Symlink;
        }
        match std::fs::File::open(&absolute) {
            Ok(file) => Located::Opened(file),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Located::Absent,
            Err(_) => Located::Unreadable,
        }
    }

    #[cfg(not(unix))]
    pub(super) fn locate_writable(&mut self, _relative: &str) -> Located {
        Located::Refused
    }
}

#[cfg(unix)]
mod unix {
    use std::ffi::OsStr;
    use std::os::fd::OwnedFd;
    use std::path::Path;

    use rustix::fs::{open, openat, Mode, OFlags};
    use rustix::io::Errno;

    use super::{safe_components, Located, PATH_SEPARATOR};

    fn classify(error: Errno) -> Located {
        if error == Errno::NOENT {
            Located::Absent
        } else if error == Errno::LOOP || error == Errno::NOTDIR {
            Located::Refused
        } else {
            Located::Unreadable
        }
    }

    fn directory_flags() -> OFlags {
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC
    }

    pub(super) fn root_directory(root: &Path) -> Located {
        match open(root, directory_flags(), Mode::empty()) {
            Ok(descriptor) => Located::Opened(std::fs::File::from(descriptor)),
            Err(error) => classify(error),
        }
    }

    fn open_parent(root: &Path, components: &[&str]) -> Result<OwnedFd, Located> {
        let mut directory = match open(root, directory_flags(), Mode::empty()) {
            Ok(descriptor) => descriptor,
            Err(error) => return Err(classify(error)),
        };
        for component in components {
            directory = match openat(
                &directory,
                OsStr::new(*component),
                directory_flags(),
                Mode::empty(),
            ) {
                Ok(descriptor) => descriptor,
                Err(error) => return Err(classify(error)),
            };
        }
        Ok(directory)
    }

    fn leaf(directory: &OwnedFd, name: &str) -> Located {
        match openat(
            directory,
            OsStr::new(name),
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
            Mode::empty(),
        ) {
            Ok(descriptor) => Located::Opened(std::fs::File::from(descriptor)),
            Err(error) if error == Errno::LOOP => Located::Symlink,
            Err(error) => classify(error),
        }
    }

    pub(super) fn locate_writable(root: &Path, relative: &str) -> Located {
        let Some(components) = safe_components(relative) else {
            return Located::Refused;
        };
        let Some((name, parents)) = components.split_last() else {
            return Located::Refused;
        };
        let directory = match open_parent(root, parents) {
            Ok(directory) => directory,
            Err(located) => return located,
        };
        match openat(
            &directory,
            OsStr::new(*name),
            OFlags::RDWR | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
            Mode::empty(),
        ) {
            Ok(descriptor) => Located::Opened(std::fs::File::from(descriptor)),
            Err(error) if error == Errno::LOOP => Located::Symlink,
            Err(error) => classify(error),
        }
    }

    pub(super) fn locate(
        root: &Path,
        cached: &mut Option<(String, OwnedFd)>,
        relative: &str,
    ) -> Located {
        let Some(components) = safe_components(relative) else {
            return Located::Refused;
        };
        let Some((name, parents)) = components.split_last() else {
            return Located::Refused;
        };
        let name = *name;
        let prefix = parents.join(&PATH_SEPARATOR.to_string());
        let matched = match cached {
            Some((current, _)) => current == &prefix,
            None => false,
        };
        if !matched {
            match open_parent(root, parents) {
                Ok(descriptor) => *cached = Some((prefix, descriptor)),
                Err(located) => {
                    *cached = None;
                    return located;
                }
            }
        }
        let Some((_, directory)) = cached.as_ref() else {
            return Located::Unreadable;
        };
        leaf(directory, name)
    }
}
