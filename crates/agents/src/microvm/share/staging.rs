use super::{
    DIRECTORY_FLAGS, FILE_FLAGS, MOUNT_NONCE_MODE, hex_bytes, open_directory, unsafe_worktree,
};
use crate::microvm::protocol::HOST_NONCE_BYTES;
use rustix::fs::{
    AtFlags, FileType, Mode, OFlags, RawMode, RenameFlags, linkat, mkdirat, openat, renameat_with,
    statat, unlinkat,
};
use shared_errors::{MicroVmStage, Result};
use std::fs::File;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

const STAGING_DIRECTORY_PREFIX: &str = ".gitvane-staging-";
const STAGED_FILE_PREFIX: &str = ".gitvane-staged-";
const STAGING_DIRECTORY_MODE: RawMode = 0o700;

pub(super) struct StagedFile {
    pub name: String,
    pub file: File,
    private: bool,
    quarantine: Option<String>,
}

impl StagedFile {
    pub fn verify(&self, file: &File) -> Result<()> {
        let expected = self.file.metadata().map_err(|_| unsafe_worktree(MicroVmStage::Mount))?;
        let actual = file.metadata().map_err(|_| unsafe_worktree(MicroVmStage::Mount))?;
        if !actual.is_file() || actual.dev() != expected.dev() || actual.ino() != expected.ino() {
            return Err(unsafe_worktree(MicroVmStage::Mount));
        }
        Ok(())
    }
}

pub(super) struct StagingDirectory {
    pub name: String,
    parent: File,
    directory: File,
}

impl StagingDirectory {
    pub fn create(worktree: &Path, device: u64) -> Result<Self> {
        let parent_path = worktree.parent().ok_or_else(|| unsafe_worktree(MicroVmStage::Mount))?;
        let parent = open_directory(parent_path, MicroVmStage::Mount)?;
        let metadata = parent.metadata().map_err(|_| unsafe_worktree(MicroVmStage::Mount))?;
        if metadata.dev() != device {
            return Err(unsafe_worktree(MicroVmStage::Mount));
        }
        let name = unique_name(STAGING_DIRECTORY_PREFIX)?;
        mkdirat(&parent, name.as_str(), Mode::from_raw_mode(STAGING_DIRECTORY_MODE))
            .map_err(|_| unsafe_worktree(MicroVmStage::Mount))?;
        let directory = match openat(&parent, name.as_str(), DIRECTORY_FLAGS, Mode::empty()) {
            Ok(directory) => File::from(directory),
            Err(_) => {
                let error = unsafe_worktree(MicroVmStage::Mount);
                return Err(match unlinkat(&parent, name.as_str(), AtFlags::REMOVEDIR) {
                    Ok(()) => error,
                    Err(_) => error.with_cleanup(unsafe_worktree(MicroVmStage::Mount)),
                });
            }
        };
        Ok(Self { name, parent, directory })
    }

    pub fn create_file(&self) -> Result<StagedFile> {
        let name = unique_name(STAGED_FILE_PREFIX)?;
        let file = File::from(
            openat(
                &self.directory,
                name.as_str(),
                OFlags::RDWR | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::from_raw_mode(MOUNT_NONCE_MODE),
            )
            .map_err(|_| unsafe_worktree(MicroVmStage::Mount))?,
        );
        Ok(StagedFile { name, file, private: true, quarantine: None })
    }

    pub fn publish(
        &self,
        worktree: &File,
        file: &File,
        temporary: &str,
        name: &str,
    ) -> Result<StagedFile> {
        let published = StagedFile {
            name: name.to_owned(),
            file: file.try_clone().map_err(|_| unsafe_worktree(MicroVmStage::Mount))?,
            private: false,
            quarantine: None,
        };
        let source = File::from(
            openat(&self.directory, temporary, FILE_FLAGS, Mode::empty())
                .map_err(|_| unsafe_worktree(MicroVmStage::Mount))?,
        );
        published.verify(&source)?;
        linkat(&self.directory, temporary, worktree, name, AtFlags::empty())
            .map_err(|_| unsafe_worktree(MicroVmStage::Mount))?;
        Ok(published)
    }

    pub fn remove(&self, worktree: &File, staged: &mut StagedFile) -> Result<()> {
        self.remove_with_interleaving(worktree, staged, || {}, || {})
    }

    pub fn remove_with_interleaving(
        &self,
        worktree: &File,
        staged: &mut StagedFile,
        before_capture: impl FnOnce(),
        after_capture: impl FnOnce(),
    ) -> Result<()> {
        if staged.private {
            let file = File::from(
                openat(&self.directory, staged.name.as_str(), FILE_FLAGS, Mode::empty())
                    .map_err(|_| unsafe_worktree(MicroVmStage::Mount))?,
            );
            staged.verify(&file)?;
            return unlinkat(&self.directory, staged.name.as_str(), AtFlags::empty())
                .map_err(|_| unsafe_worktree(MicroVmStage::Mount));
        }
        if staged.quarantine.is_none() {
            let name = unique_name(STAGED_FILE_PREFIX)?;
            before_capture();
            match renameat_with(
                worktree,
                staged.name.as_str(),
                &self.directory,
                name.as_str(),
                RenameFlags::NOREPLACE,
            ) {
                Ok(()) => staged.quarantine = Some(name),
                Err(rustix::io::Errno::NOENT) => return Ok(()),
                Err(_) => return Err(unsafe_worktree(MicroVmStage::Mount)),
            }
            after_capture();
        }
        let name =
            staged.quarantine.as_ref().ok_or_else(|| unsafe_worktree(MicroVmStage::Mount))?;
        let captured = statat(&self.directory, name.as_str(), AtFlags::SYMLINK_NOFOLLOW)
            .map_err(|_| unsafe_worktree(MicroVmStage::Mount))?;
        let expected = staged.file.metadata().map_err(|_| unsafe_worktree(MicroVmStage::Mount))?;
        if FileType::from_raw_mode(captured.st_mode) != FileType::RegularFile
            || i128::from(captured.st_dev) != i128::from(expected.dev())
            || i128::from(captured.st_ino) != i128::from(expected.ino())
        {
            renameat_with(
                &self.directory,
                name.as_str(),
                worktree,
                staged.name.as_str(),
                RenameFlags::NOREPLACE,
            )
            .map_err(|_| unsafe_worktree(MicroVmStage::Mount))?;
            staged.quarantine = None;
            return Err(unsafe_worktree(MicroVmStage::Mount));
        }
        unlinkat(&self.directory, name.as_str(), AtFlags::empty())
            .map_err(|_| unsafe_worktree(MicroVmStage::Mount))?;
        staged.quarantine = None;
        Ok(())
    }

    pub fn remove_directory(&self) -> Result<()> {
        unlinkat(&self.parent, self.name.as_str(), AtFlags::REMOVEDIR)
            .map_err(|_| unsafe_worktree(MicroVmStage::Mount))
    }
}

fn unique_name(prefix: &str) -> Result<String> {
    let mut nonce = [0_u8; HOST_NONCE_BYTES];
    getrandom::fill(&mut nonce).map_err(|_| unsafe_worktree(MicroVmStage::Mount))?;
    Ok(format!("{prefix}{}", hex_bytes(&nonce)))
}
