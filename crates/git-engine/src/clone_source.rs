use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use git2::{Oid, PackBuilderStage, Repository};
use rustix::fs::OFlags;
use rustix::process::geteuid;
use shared_errors::Error;
use tempfile::TempDir;

use crate::clone_process::open_local_repository;
use crate::ref_prefixes::LOCAL_BRANCH_REF_PREFIX;
use crate::remotes::{FILE_SCHEME_PREFIX, filesystem_remote_path, is_filesystem_url};
use crate::repository::git_err;

const OPERATION: &str = "remote_clone";
const SOURCE_SUFFIXES: [&str; 3] = ["", ".git", ".bundle"];
const ORIGIN_REMOTE: &str = "origin";
const HEAD_REF: &str = "HEAD";
const OBJECTS_DIRECTORY: &str = "objects";
const PACK_DIRECTORY: &str = "pack";
const ALTERNATES_FILE: &str = "info/alternates";
const DEFAULT_PACK_MODE: u32 = 0;
const UNPACKED_PREFIX: &str = ".gitvane-bundle-";
const COMMON_BRANCHES: [&str; 2] = ["refs/heads/main", "refs/heads/master"];
const CANCELLED: &str = "the clone was cancelled";
const NON_UTF8_SOURCE: &str = "the absolute path of the source is not valid UTF-8";
const LINKED_OTHER_KIND: &str = "an object file of the source changed while it was cloned";
const OBJECT_FILE_MODE: u32 = 0o444;

const BUNDLE_READ_BYTES: usize = 64 * 1024;
const MAX_BUNDLE_HEADER_BYTES: u64 = 8 * 1024 * 1024;
const BUNDLE_START: &[u8] = b"# v";
const BUNDLE_VERSION_2: &str = "# v2 git bundle";
const BUNDLE_VERSION_3: &str = "# v3 git bundle";
const CAPABILITY_PREFIX: char = '@';
const PREREQUISITE_PREFIX: char = '-';
const FIELD_SEPARATOR: char = ' ';
const SUPPORTED_CAPABILITY: &str = "@object-format=sha1";
const NOT_A_BUNDLE: &str = "it is not a Git bundle";
const MALFORMED_BUNDLE: &str = "its header is malformed";
const INCOMPLETE_BUNDLE: &str =
    "it needs commits that it does not hold; fetch it into the repository it was made for";
const UNSUPPORTED_BUNDLE: &str = "it needs a capability that GitVane does not support";

pub(crate) type ObjectProgress<'a> = dyn FnMut(usize, usize) -> bool + 'a;

pub(crate) struct CloneSource {
    repository: PathBuf,
    remote_url: String,
    shares_files: bool,
    unpacked: Option<TempDir>,
}

fn failed(error: git2::Error) -> Error {
    git_err(OPERATION, error)
}

fn io_failure(error: io::Error) -> Error {
    Error::Git { operation: OPERATION, detail: error.to_string() }
}

fn refused(detail: &str) -> Error {
    Error::Git { operation: OPERATION, detail: detail.to_owned() }
}

fn advance(progress: &mut ObjectProgress<'_>, completed: usize, total: usize) -> Result<(), Error> {
    if progress(completed, total) { Ok(()) } else { Err(refused(CANCELLED)) }
}

fn absolute_url(path: &str) -> Result<String, Error> {
    std::path::absolute(path)
        .map_err(io_failure)?
        .into_os_string()
        .into_string()
        .map_err(|_| Error::Validation { reason: NON_UTF8_SOURCE.to_owned() })
}

impl CloneSource {
    pub(crate) fn resolve(
        url: &str,
        parent: &Path,
        progress: &mut ObjectProgress<'_>,
    ) -> Result<Option<Self>, Error> {
        if !is_filesystem_url(url) {
            return Ok(None);
        }
        let (scheme, path) = match url.strip_prefix(FILE_SCHEME_PREFIX) {
            Some(path) => (FILE_SCHEME_PREFIX, path),
            None => ("", url),
        };
        let found = SOURCE_SUFFIXES
            .into_iter()
            .find(|suffix| Path::new(&format!("{path}{suffix}")).exists());
        let remote_url = match found {
            Some(suffix) => format!("{scheme}{path}{suffix}"),
            None => url.to_owned(),
        };
        let Some(repository) = filesystem_remote_path(&remote_url, None)? else {
            return Ok(None);
        };
        let remote_url = match scheme.is_empty() && Path::new(&remote_url).is_relative() {
            true => absolute_url(&remote_url)?,
            false => remote_url,
        };
        if !is_bundle(&repository)? {
            let shares_files = scheme.is_empty();
            return Ok(Some(Self { repository, remote_url, shares_files, unpacked: None }));
        }
        let unpacked = tempfile::Builder::new()
            .prefix(UNPACKED_PREFIX)
            .tempdir_in(parent)
            .map_err(io_failure)?;
        unbundle(&repository, unpacked.path(), progress)?;
        Ok(Some(Self {
            repository: unpacked.path().to_path_buf(),
            remote_url,
            shares_files: true,
            unpacked: Some(unpacked),
        }))
    }

    pub(crate) fn repository(&self) -> &Path {
        &self.repository
    }

    pub(crate) fn fetch_url(&self) -> String {
        match &self.unpacked {
            Some(unpacked) => unpacked.path().to_string_lossy().into_owned(),
            None => self.remote_url.clone(),
        }
    }

    pub(crate) fn name_remote(
        &self,
        clone: &Repository,
        rewritten_from: Option<&str>,
    ) -> Result<(), Error> {
        let url = match (rewritten_from, &self.unpacked) {
            (Some(typed), _) => typed,
            (None, Some(_)) => &self.remote_url,
            (None, None) => return Ok(()),
        };
        clone.remote_set_url(ORIGIN_REMOTE, url).map_err(failed)
    }

    pub(crate) fn copy_objects(
        &self,
        clone: &Repository,
        only_tips: bool,
        progress: &mut ObjectProgress<'_>,
    ) -> Result<(), Error> {
        let source = open_local_repository(&self.repository)?;
        if only_tips {
            pack_tips(&source, clone, progress)
        } else if self.shares_files {
            share_object_files(&source, clone, progress)
        } else {
            Ok(())
        }
    }
}

fn pack_tips(
    source: &Repository,
    clone: &Repository,
    progress: &mut ObjectProgress<'_>,
) -> Result<(), Error> {
    let mut pack = source.packbuilder().map_err(failed)?;
    for reference in source.references().map_err(failed)? {
        let reference = reference.map_err(failed)?;
        if (reference.is_branch() || reference.is_tag())
            && let Some(tip) = reference.target()
        {
            pack.insert_recursive(tip, None).map_err(failed)?;
        }
        advance(progress, 0, pack.object_count())?;
    }
    if source.head_detached().map_err(failed)?
        && let Some(head) = source.head().map_err(failed)?.target()
    {
        pack.insert_recursive(head, None).map_err(failed)?;
    }
    let total = pack.object_count();
    if total == 0 {
        return Ok(());
    }
    pack.set_progress_callback(move |stage, current, _| match stage {
        PackBuilderStage::AddingObjects => progress(0, total),
        PackBuilderStage::Deltafication => progress((current as usize).min(total), total),
    })
    .map_err(failed)?;
    let packs = clone.commondir().join(OBJECTS_DIRECTORY).join(PACK_DIRECTORY);
    fs::create_dir_all(&packs).map_err(io_failure)?;
    pack.write(&packs, DEFAULT_PACK_MODE).map_err(failed)
}

fn share_object_files(
    source: &Repository,
    clone: &Repository,
    progress: &mut ObjectProgress<'_>,
) -> Result<(), Error> {
    let from = source.commondir().join(OBJECTS_DIRECTORY);
    let to = clone.commondir().join(OBJECTS_DIRECTORY);
    if from.join(ALTERNATES_FILE).exists() {
        return Ok(());
    }
    let mut files = Vec::new();
    if !list_files(&from, Path::new(""), &mut files)? {
        return Ok(());
    }
    for (completed, file) in files.iter().enumerate() {
        advance(progress, completed, files.len())?;
        let (original, target) = (from.join(file), to.join(file));
        if let Some(directory) = target.parent() {
            fs::create_dir_all(directory).map_err(io_failure)?;
        }
        if !is_own_file(&original)? || fs::hard_link(&original, &target).is_err() {
            copy_object_file(&original, &target)?;
        } else if !is_own_file(&target)? {
            return Err(refused(LINKED_OTHER_KIND));
        }
    }
    advance(progress, files.len(), files.len())
}

fn is_own_file(path: &Path) -> Result<bool, Error> {
    let metadata = fs::symlink_metadata(path).map_err(io_failure)?;
    Ok(metadata.is_file() && metadata.uid() == geteuid().as_raw())
}

fn copy_object_file(original: &Path, target: &Path) -> Result<(), Error> {
    let flags = OFlags::NOFOLLOW | OFlags::NONBLOCK;
    let mut original = File::options()
        .read(true)
        .custom_flags(flags.bits() as i32)
        .open(original)
        .map_err(io_failure)?;
    if !original.metadata().map_err(io_failure)?.is_file() {
        return Err(refused(LINKED_OTHER_KIND));
    }
    let mut target = File::options()
        .write(true)
        .create_new(true)
        .mode(OBJECT_FILE_MODE)
        .open(target)
        .map_err(io_failure)?;
    io::copy(&mut original, &mut target).map(|_| ()).map_err(io_failure)
}

fn list_files(root: &Path, directory: &Path, files: &mut Vec<PathBuf>) -> Result<bool, Error> {
    for entry in fs::read_dir(root.join(directory)).map_err(io_failure)? {
        let entry = entry.map_err(io_failure)?;
        let kind = entry.file_type().map_err(io_failure)?;
        let path = directory.join(entry.file_name());
        if kind.is_file() {
            files.push(path);
        } else if !kind.is_dir() || !list_files(root, &path, files)? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn is_bundle(source: &Path) -> Result<bool, Error> {
    if !source.is_file() {
        return Ok(false);
    }
    let mut start = Vec::new();
    File::open(source)
        .and_then(|file| file.take(BUNDLE_START.len() as u64).read_to_end(&mut start))
        .map_err(io_failure)?;
    Ok(start == BUNDLE_START)
}

fn unbundle(file: &Path, target: &Path, progress: &mut ObjectProgress<'_>) -> Result<(), Error> {
    let refused = |detail: &str| Error::BundleRefused {
        file: file.display().to_string(),
        detail: detail.to_owned(),
    };
    let bundle = File::open(file).map_err(|error| refused(&error.to_string()))?;
    let mut bundle = BufReader::with_capacity(BUNDLE_READ_BYTES, bundle);
    let references = read_header(&mut bundle).map_err(refused)?;
    let repository = Repository::init_bare(target).map_err(failed)?;
    let odb = repository.odb().map_err(failed)?;
    let mut pack = odb.packwriter().map_err(failed)?;
    pack.progress(|received| progress(received.indexed_objects(), received.total_objects()));
    io::copy(&mut bundle, &mut pack).map_err(|error| refused(&error.to_string()))?;
    pack.commit().map_err(|error| refused(error.message()))?;
    drop(pack);
    let mut head = None;
    for (oid, name) in &references {
        if name == HEAD_REF {
            head = Some(*oid);
        } else {
            repository.reference(name, *oid, true, "").map_err(|error| refused(error.message()))?;
        }
    }
    let Some(head) = head else { return Ok(()) };
    match head_branch(&repository, head, &references)? {
        Some(branch) => repository.set_head(branch),
        None => repository.set_head_detached(head),
    }
    .map_err(failed)
}

fn head_branch<'names>(
    repository: &Repository,
    head: Oid,
    references: &'names [(Oid, String)],
) -> Result<Option<&'names str>, Error> {
    let unborn = repository.find_reference(HEAD_REF).map_err(failed)?;
    let initial = unborn.symbolic_target().map_err(failed)?;
    let branches = || {
        references
            .iter()
            .filter(move |(oid, name)| *oid == head && name.starts_with(LOCAL_BRANCH_REF_PREFIX))
            .map(|(_, name)| name.as_str())
    };
    Ok(initial
        .into_iter()
        .chain(COMMON_BRANCHES)
        .find_map(|usual| branches().find(|branch| *branch == usual))
        .or_else(|| branches().next()))
}

fn read_header(bundle: &mut impl BufRead) -> Result<Vec<(Oid, String)>, &'static str> {
    let mut header = bundle.take(MAX_BUNDLE_HEADER_BYTES);
    let versioned = match header_line(&mut header).ok_or(NOT_A_BUNDLE)?.as_str() {
        BUNDLE_VERSION_2 => false,
        BUNDLE_VERSION_3 => true,
        _ => return Err(NOT_A_BUNDLE),
    };
    let mut references = Vec::new();
    loop {
        let line = header_line(&mut header).ok_or(MALFORMED_BUNDLE)?;
        if line.is_empty() {
            return Ok(references);
        }
        if line.starts_with(PREREQUISITE_PREFIX) {
            return Err(INCOMPLETE_BUNDLE);
        }
        if versioned && line.starts_with(CAPABILITY_PREFIX) {
            if line != SUPPORTED_CAPABILITY {
                return Err(UNSUPPORTED_BUNDLE);
            }
            continue;
        }
        let (oid, name) = line.split_once(FIELD_SEPARATOR).ok_or(MALFORMED_BUNDLE)?;
        let oid = Oid::from_str(oid).map_err(|_| MALFORMED_BUNDLE)?;
        references.push((oid, name.to_owned()));
    }
}

fn header_line(header: &mut impl BufRead) -> Option<String> {
    let mut line = Vec::new();
    header.read_until(b'\n', &mut line).ok()?;
    if line.pop()? != b'\n' {
        return None;
    }
    String::from_utf8(line).ok()
}
