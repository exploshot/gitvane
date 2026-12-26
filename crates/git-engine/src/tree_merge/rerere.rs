use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Component, Path, PathBuf};

use git2::{Config, ErrorCode, ObjectFormat, Repository};
use sha1::{Digest, Sha1};
use sha2::Sha256;
use shared_errors::Error;

use super::content::marker_size_for;
use crate::GitEnvironmentPolicy;
use crate::atomic_write::{publish, publish_if_matches};
use crate::external_filter::with_clean_filters;
use crate::index_lock_retry::{IndexAttempt, SystemIndexLockWait, retry_index_lock};
use crate::repository::git_err;

const OPERATION: &str = "rerere";
const CACHE: &str = "rr-cache";
const TRACKING: &str = "MERGE_RR";
const TRACKING_LOCK: &str = "MERGE_RR.lock";
const PREIMAGE: &str = "preimage";
const POSTIMAGE: &str = "postimage";
const THISIMAGE: &str = "thisimage";
pub(crate) const MAX_FILE_BYTES: u64 = 16 * 1024 * 1024;
const MAX_TRACKING_BYTES: u64 = 1024 * 1024;
const MAX_PATHS: usize = 4096;
const MAX_VARIANTS: u32 = 1024;
const MAX_NESTING: usize = 64;
const MODE_MASK: u32 = 0o170000;
const REGULAR_MODE: u32 = 0o100000;
const SHA1_HEX_LENGTH: usize = 40;
const SHA256_HEX_LENGTH: usize = 64;

#[derive(Clone)]
struct Entry {
    id: String,
    variant: u32,
    path: Vec<u8>,
}

impl Entry {
    fn image(&self, cache: &Path, image: &str) -> PathBuf {
        let name =
            if self.variant == 0 { image.to_owned() } else { format!("{image}.{}", self.variant) };
        cache.join(&self.id).join(name)
    }

    fn token(&self) -> String {
        if self.variant == 0 { self.id.clone() } else { format!("{}.{}", self.id, self.variant) }
    }
}

struct TrackingLock {
    path: PathBuf,
    file: File,
    published: bool,
}

impl TrackingLock {
    fn acquire(repo: &Repository) -> Result<Self, Error> {
        let path = repo.path().join(TRACKING_LOCK);
        let file = OpenOptions::new().write(true).create_new(true).open(&path).map_err(failure)?;
        Ok(Self { path, file, published: false })
    }

    fn finish(mut self, entries: &BTreeMap<Vec<u8>, Entry>) -> Result<(), Error> {
        use std::io::Write;
        let mut bytes = Vec::new();
        for entry in entries.values() {
            bytes.extend_from_slice(entry.token().as_bytes());
            bytes.push(b'\t');
            bytes.extend_from_slice(&entry.path);
            bytes.push(0);
        }
        if bytes.len() as u64 > MAX_TRACKING_BYTES {
            return Err(failure("MERGE_RR exceeds the size limit"));
        }
        self.file.write_all(&bytes).map_err(failure)?;
        crate::atomic_write::sync_file(&self.file).map_err(failure)?;
        let target = self.path.with_file_name(TRACKING);
        fs::rename(&self.path, target).map_err(failure)?;
        self.published = true;
        Ok(())
    }
}

impl Drop for TrackingLock {
    fn drop(&mut self) {
        if !self.published
            && let Err(error) = fs::remove_file(&self.path)
        {
            tracing::warn!(%error, "rerere tracking lock could not be removed");
        }
    }
}

pub fn run(repo: &Repository, policy: GitEnvironmentPolicy) -> Result<Vec<String>, Error> {
    run_resolving(repo, policy).map(|(messages, _)| messages)
}

// Also names the paths that got a recorded resolution.
pub(crate) fn run_resolving(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
) -> Result<(Vec<String>, Vec<Vec<u8>>), Error> {
    let config = repo.config().map_err(|error| git_err(OPERATION, error))?;
    let Some(cache) = enabled_cache(repo, &config)? else {
        return Ok((Vec::new(), Vec::new()));
    };
    let auto_update = boolean(&config, "rerere.autoUpdate")? == Some(true);
    let lock = TrackingLock::acquire(repo)?;
    let mut entries = read_tracking(repo)?;
    let index = repo.index().map_err(|error| git_err(OPERATION, error))?;
    let mut candidates = BTreeSet::new();
    for conflict in index.conflicts().map_err(|error| git_err(OPERATION, error))? {
        let conflict = conflict.map_err(|error| git_err(OPERATION, error))?;
        if let (Some(ours), Some(theirs)) = (conflict.our, conflict.their)
            && ours.mode & MODE_MASK == REGULAR_MODE
            && theirs.mode & MODE_MASK == REGULAR_MODE
        {
            candidates.insert(ours.path);
        }
        if candidates.len() > MAX_PATHS {
            return Err(failure("too many rerere paths"));
        }
    }
    candidates.extend(entries.keys().cloned());
    if candidates.len() > MAX_PATHS {
        return Err(failure("too many rerere paths"));
    }
    let mut messages = Vec::new();
    let mut resolved = Vec::new();
    for path in candidates {
        let previous = entries.get(&path).cloned();
        match process_path(repo, policy, &cache, &path, previous, auto_update) {
            Ok((entry, message, replayed)) => {
                if replayed {
                    resolved.push(path.clone());
                }
                match entry {
                    Some(entry) => {
                        entries.insert(path, entry);
                    }
                    None => {
                        entries.remove(&path);
                    }
                }
                messages.extend(message);
            }
            Err(error) => messages.push(format!("warning: {error}")),
        }
    }
    lock.finish(&entries)?;
    Ok((messages, resolved))
}

fn process_path(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
    cache: &Path,
    path: &[u8],
    previous: Option<Entry>,
    auto_update: bool,
) -> Result<(Option<Entry>, Option<String>, bool), Error> {
    let target = worktree_path(repo, path)?;
    let Some(contents) = read_optional(&target, MAX_FILE_BYTES)? else {
        return Ok((None, None, false));
    };
    let marker_size = marker_size_for(repo, path)?;
    let normalized = normalize(&contents, marker_size, false)?;
    if let Some(entry) = &previous
        && normalized.hunks.is_empty()
    {
        check_entry_directory(cache, entry)?;
        read_preimage(repo, cache, entry)?;
        publish(&entry.image(cache, POSTIMAGE), &contents, false).map_err(failure)?;
        let message = format!("Recorded resolution for '{}'.", display(path));
        return Ok((None, Some(message), false));
    }
    if normalized.hunks.is_empty() {
        return Ok((None, None, false));
    }
    let id = conflict_id(repo, &normalized.hunks)?;
    let directory = cache.join(&id);
    ensure_directory(&directory)?;
    let variants = variants(&directory)?;
    for variant in &variants {
        let entry = Entry { id: id.clone(), variant: *variant, path: path.to_vec() };
        match replay(repo, cache, &entry, &normalized) {
            Ok(Some(resolved)) => {
                apply_resolution(repo, policy, &target, path, &contents, &resolved, auto_update)?;
                return Ok((None, Some(resolved_message(path, auto_update)), true));
            }
            Ok(None) => {}
            Err(error) => tracing::warn!(%error, "rerere cache variant ignored"),
        }
    }
    if let Some(entry) = previous
        && entry.id == id
        && read_optional(&entry.image(cache, POSTIMAGE), MAX_FILE_BYTES)?.is_none()
    {
        publish(&entry.image(cache, PREIMAGE), &normalized.bytes, false).map_err(failure)?;
        return Ok((Some(entry), None, false));
    }
    let variant = (0..MAX_VARIANTS)
        .find(|candidate| !variants.contains(candidate))
        .ok_or_else(|| failure("too many rerere variants"))?;
    let entry = Entry { id, variant, path: path.to_vec() };
    publish(&entry.image(cache, PREIMAGE), &normalized.bytes, true).map_err(failure)?;
    let message = format!("Recorded preimage for '{}'.", display(path));
    Ok((Some(entry), Some(message), false))
}

fn resolved_message(path: &[u8], auto_update: bool) -> String {
    if auto_update {
        format!("Staged '{}' using previous resolution.", display(path))
    } else {
        format!("Resolved '{}' using previous resolution.", display(path))
    }
}

fn replay(
    repo: &Repository,
    cache: &Path,
    entry: &Entry,
    current: &Normalized,
) -> Result<Option<Vec<u8>>, Error> {
    check_entry_directory(cache, entry)?;
    let Some(postimage) = read_optional(&entry.image(cache, POSTIMAGE), MAX_FILE_BYTES)? else {
        return Ok(None);
    };
    let preimage = read_preimage(repo, cache, entry)?;
    publish(&entry.image(cache, THISIMAGE), &current.bytes, false).map_err(failure)?;
    let mut base = git2::MergeFileInput::new();
    let mut ours = git2::MergeFileInput::new();
    let mut theirs = git2::MergeFileInput::new();
    base.content(&preimage);
    ours.content(&current.bytes);
    theirs.content(&postimage);
    let result =
        git2::merge_file(&base, &ours, &theirs, None).map_err(|error| git_err(OPERATION, error))?;
    if !result.is_automergeable() {
        return Ok(None);
    }
    if result.content().len() as u64 > MAX_FILE_BYTES {
        return Err(failure("rerere result exceeds the size limit"));
    }
    let touched = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(entry.image(cache, POSTIMAGE))
        .and_then(|file| file.set_modified(std::time::SystemTime::now()));
    if let Err(error) = touched {
        tracing::warn!(%error, "rerere resolution usage time could not be updated");
    }
    Ok(Some(result.content().to_vec()))
}

fn read_preimage(repo: &Repository, cache: &Path, entry: &Entry) -> Result<Vec<u8>, Error> {
    let preimage = read_optional(&entry.image(cache, PREIMAGE), MAX_FILE_BYTES)?
        .ok_or_else(|| failure("rerere preimage is missing"))?;
    let mut sizes = BTreeSet::new();
    for line in preimage.split_inclusive(|byte| *byte == b'\n') {
        let size = line.iter().take_while(|byte| **byte == b'<').count();
        if size > 0 && line.get(size) == Some(&b'\n') {
            sizes.insert(u16::try_from(size).map_err(failure)?);
            if sizes.len() > MAX_NESTING {
                return Err(failure("too many rerere preimage marker sizes"));
            }
        }
    }
    for size in sizes {
        match normalize(&preimage, size, true) {
            Ok(parsed)
                if !parsed.hunks.is_empty() && conflict_id(repo, &parsed.hunks)? == entry.id =>
            {
                return Ok(preimage);
            }
            Ok(_) => {}
            Err(error) => tracing::debug!(%error, "rerere preimage marker size did not match"),
        }
    }
    Err(failure("rerere preimage does not match its conflict id"))
}

fn apply_resolution(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
    target: &Path,
    path: &[u8],
    previous: &[u8],
    resolution: &[u8],
    auto_update: bool,
) -> Result<(), Error> {
    if !publish_if_matches(target, resolution, previous).map_err(failure)? {
        return Err(failure("rerere working file changed during replay"));
    }
    if !auto_update {
        return Ok(());
    }
    let workdir = repo.workdir().ok_or_else(|| failure("rerere requires a worktree"))?;
    let workdir = workdir.to_str().ok_or_else(|| failure("worktree path is not UTF-8"))?;
    retry_index_lock(workdir, &mut SystemIndexLockWait, &|| Ok(()), || {
        let mut index = repo.index().map_err(|error| git_err(OPERATION, error))?;
        index.read(true).map_err(|error| git_err(OPERATION, error))?;
        with_clean_filters(repo, policy, || {
            index
                .add_path(Path::new(OsStr::from_bytes(path)))
                .map_err(|error| git_err(OPERATION, error))
        })?;
        match index.write() {
            Ok(()) => Ok(IndexAttempt::Complete(())),
            Err(error) if error.code() == ErrorCode::Locked => Ok(IndexAttempt::Locked),
            Err(error) => Err(git_err(OPERATION, error)),
        }
    })?;
    crate::tree_switch::notify_index_changed(repo, policy, false, false)
}

pub fn clear(repo: &Repository) -> Result<(), Error> {
    let config = repo.config().map_err(|error| git_err(OPERATION, error))?;
    let Some(cache) = enabled_cache(repo, &config)? else {
        return Ok(());
    };
    let lock = TrackingLock::acquire(repo)?;
    let entries = read_tracking(repo)?;
    for entry in entries.values() {
        if !directory_exists(&cache.join(&entry.id))? {
            continue;
        }
        check_entry_directory(&cache, entry)?;
        if read_optional(&entry.image(&cache, POSTIMAGE), MAX_FILE_BYTES)?.is_some() {
            continue;
        }
        for image in [PREIMAGE, THISIMAGE] {
            remove_optional(&entry.image(&cache, image))?;
        }
        match fs::remove_dir(cache.join(&entry.id)) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::DirectoryNotEmpty => {}
            Err(error) => return Err(failure(error)),
        }
    }
    remove_optional(&repo.path().join(TRACKING))?;
    drop(lock);
    Ok(())
}

fn read_tracking(repo: &Repository) -> Result<BTreeMap<Vec<u8>, Entry>, Error> {
    let mut entries = BTreeMap::new();
    let Some(bytes) = read_optional(&repo.path().join(TRACKING), MAX_TRACKING_BYTES)? else {
        return Ok(entries);
    };
    if !bytes.is_empty() && !bytes.ends_with(&[0]) {
        return Err(failure("unterminated MERGE_RR record"));
    }
    let id_len = match repo.object_format() {
        ObjectFormat::Sha1 => SHA1_HEX_LENGTH,
        ObjectFormat::Sha256 => SHA256_HEX_LENGTH,
        format => return Err(failure(format!("unsupported object format: {format:?}"))),
    };
    if bytes.is_empty() {
        return Ok(entries);
    }
    for record in bytes[..bytes.len() - 1].split(|byte| *byte == 0) {
        let tab = record
            .iter()
            .position(|byte| *byte == b'\t')
            .ok_or_else(|| failure("MERGE_RR record has no path"))?;
        let token = std::str::from_utf8(&record[..tab]).map_err(failure)?;
        let (id, variant) = match token.split_once('.') {
            Some((id, variant)) => {
                let variant = variant.parse::<u32>().map_err(failure)?;
                if variant == 0 || variant >= MAX_VARIANTS {
                    return Err(failure("invalid rerere variant"));
                }
                (id, variant)
            }
            None => (token, 0),
        };
        if id.len() != id_len
            || !id.bytes().all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
        {
            return Err(failure("invalid rerere conflict id"));
        }
        let path = record[tab + 1..].to_vec();
        validate_relative(&path)?;
        let entry = Entry { id: id.to_owned(), variant, path: path.clone() };
        if entries.insert(path, entry).is_some() || entries.len() > MAX_PATHS {
            return Err(failure("invalid or oversized MERGE_RR path list"));
        }
    }
    Ok(entries)
}

fn variants(directory: &Path) -> Result<BTreeSet<u32>, Error> {
    let mut variants = BTreeSet::new();
    for (count, file) in fs::read_dir(directory).map_err(failure)?.enumerate() {
        if count >= MAX_VARIANTS as usize * 3 {
            return Err(failure("too many rerere cache files"));
        }
        let file = file.map_err(failure)?;
        let name = file.file_name();
        let name = name.to_str().ok_or_else(|| failure("invalid rerere cache filename"))?;
        for image in [PREIMAGE, POSTIMAGE, THISIMAGE] {
            if name == image {
                variants.insert(0);
            } else if let Some(suffix) =
                name.strip_prefix(image).and_then(|tail| tail.strip_prefix('.'))
            {
                let variant = suffix.parse::<u32>().map_err(failure)?;
                if variant == 0 || variant >= MAX_VARIANTS {
                    return Err(failure("invalid rerere cache variant"));
                }
                variants.insert(variant);
            }
        }
    }
    Ok(variants)
}

fn check_entry_directory(cache: &Path, entry: &Entry) -> Result<(), Error> {
    if !directory_exists(cache)? || !directory_exists(&cache.join(&entry.id))? {
        return Err(failure("rerere cache directory is missing"));
    }
    Ok(())
}

fn directory_exists(path: &Path) -> Result<bool, Error> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() => Ok(true),
        Ok(_) => Err(failure("rerere directory is a symlink or is not a directory")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(failure(error)),
    }
}

fn ensure_directory(path: &Path) -> Result<(), Error> {
    if !directory_exists(path)? {
        fs::create_dir(path).map_err(failure)?;
    }
    Ok(())
}

fn validate_relative(bytes: &[u8]) -> Result<(), Error> {
    let path = Path::new(OsStr::from_bytes(bytes));
    if bytes.is_empty()
        || bytes.contains(&0)
        || path.components().any(|component| {
            !matches!(component, Component::Normal(_))
                || component.as_os_str().as_bytes().eq_ignore_ascii_case(b".git")
        })
    {
        return Err(failure("unsafe rerere path"));
    }
    Ok(())
}

fn worktree_path(repo: &Repository, bytes: &[u8]) -> Result<PathBuf, Error> {
    validate_relative(bytes)?;
    let mut target =
        repo.workdir().ok_or_else(|| failure("rerere requires a worktree"))?.to_path_buf();
    let relative = Path::new(OsStr::from_bytes(bytes));
    let mut parts = relative.components().peekable();
    while let Some(part) = parts.next() {
        target.push(part);
        if parts.peek().is_some() && !directory_exists(&target)? {
            return Err(failure("rerere working file parent is missing"));
        }
    }
    Ok(target)
}

pub(crate) fn read_optional(path: &Path, limit: u64) -> Result<Option<Vec<u8>>, Error> {
    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(failure(error)),
    };
    let metadata = file.metadata().map_err(failure)?;
    if !metadata.is_file() || metadata.len() > limit {
        return Err(failure("rerere image is not a bounded regular file"));
    }
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes).map_err(failure)?;
    if bytes.len() as u64 > limit {
        return Err(failure("rerere image grew past the size limit"));
    }
    Ok(Some(bytes))
}

fn remove_optional(path: &Path) -> Result<(), Error> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(failure(error)),
    }
}

fn enabled_cache(repo: &Repository, config: &Config) -> Result<Option<PathBuf>, Error> {
    let cache = repo.commondir().join(CACHE);
    let enabled = match boolean(config, "rerere.enabled")? {
        Some(value) => value,
        None => directory_exists(&cache)?,
    };
    if !enabled {
        return Ok(None);
    }
    ensure_directory(&cache)?;
    Ok(Some(cache))
}

fn boolean(config: &Config, key: &str) -> Result<Option<bool>, Error> {
    match config.get_bool(key) {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(None),
        Err(error) => Err(git_err(OPERATION, error)),
    }
}

struct Normalized {
    bytes: Vec<u8>,
    hunks: Vec<Vec<u8>>,
}

fn conflict_id(repo: &Repository, hunks: &[Vec<u8>]) -> Result<String, Error> {
    match repo.object_format() {
        ObjectFormat::Sha256 => {
            let mut hash = Sha256::new();
            for hunk in hunks {
                hash.update(hunk);
            }
            Ok(format!("{:x}", hash.finalize()))
        }
        ObjectFormat::Sha1 => {
            let mut hash = Sha1::new();
            for hunk in hunks {
                hash.update(hunk);
            }
            Ok(format!("{:x}", hash.finalize()))
        }
        format => Err(failure(format!("unsupported object format: {format:?}"))),
    }
}

fn normalize(bytes: &[u8], size: u16, canonical: bool) -> Result<Normalized, Error> {
    if size == 0 || bytes.contains(&0) {
        return Err(failure("rerere requires text and a nonzero conflict marker size"));
    }
    let lines: Vec<&[u8]> = bytes.split_inclusive(|byte| *byte == b'\n').collect();
    let mut position = 0;
    let mut output = Normalized { bytes: Vec::new(), hunks: Vec::new() };
    while position < lines.len() {
        if marker(lines[position], b'<', size, canonical) {
            position += 1;
            let (block, sides) = conflict(&lines, &mut position, size, canonical, 0)?;
            output.bytes.extend_from_slice(&block);
            output.hunks.push(sides);
        } else {
            output.bytes.extend_from_slice(lines[position]);
            position += 1;
        }
    }
    Ok(output)
}

fn conflict(
    lines: &[&[u8]],
    position: &mut usize,
    size: u16,
    canonical: bool,
    depth: usize,
) -> Result<(Vec<u8>, Vec<u8>), Error> {
    if depth >= MAX_NESTING {
        return Err(failure("rerere conflict nesting exceeds the limit"));
    }
    let mut sides = [Vec::new(), Vec::new()];
    let mut side = 0;
    let mut in_base = false;
    while *position < lines.len() {
        let line = lines[*position];
        *position += 1;
        if marker(line, b'<', size, canonical) {
            let (nested, _) = conflict(lines, position, size, canonical, depth + 1)?;
            sides[if in_base { 1 } else { side }].extend_from_slice(&nested);
        } else if marker(line, b'|', size, canonical) && side == 0 && !in_base {
            in_base = true;
        } else if marker(line, b'=', size, canonical) && side == 0 {
            side = 1;
            in_base = false;
        } else if marker(line, b'>', size, canonical) && side == 1 {
            if sides[0] > sides[1] {
                sides.swap(0, 1);
            }
            let mut block = Vec::new();
            for (byte, contents) in
                [(b'<', sides[0].as_slice()), (b'=', sides[1].as_slice()), (b'>', b"".as_slice())]
            {
                block.extend(std::iter::repeat_n(byte, usize::from(size)));
                block.push(b'\n');
                block.extend_from_slice(contents);
            }
            let mut hash = std::mem::take(&mut sides[0]);
            hash.push(0);
            hash.extend_from_slice(&sides[1]);
            hash.push(0);
            return Ok((block, hash));
        } else if b"|=>".iter().any(|byte| marker(line, *byte, size, canonical)) {
            return Err(failure("invalid rerere conflict marker order"));
        } else if !in_base {
            sides[side].extend_from_slice(line);
        }
    }
    Err(failure("unterminated rerere conflict"))
}

fn marker(line: &[u8], byte: u8, size: u16, canonical: bool) -> bool {
    let size = usize::from(size);
    line.len() > size
        && line[..size].iter().all(|candidate| *candidate == byte)
        && if matches!(byte, b'=' | b'|') || canonical {
            line[size].is_ascii_whitespace()
        } else {
            line[size] == b' '
        }
}

fn display(path: &[u8]) -> String {
    String::from_utf8_lossy(path).into_owned()
}

fn failure(error: impl std::fmt::Display) -> Error {
    Error::Git { operation: OPERATION, detail: error.to_string() }
}
