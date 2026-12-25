use std::collections::HashSet;
use std::fs::File;
use std::io::{Read, Write};
use std::path::Path;

use git2::{Object, ObjectFormat, Oid, Repository};
use shared_errors::Error;
use shared_types::BundleCreateRequest;

use crate::purge_repack::{Walker, shallow_boundaries};
use crate::ref_ledger::is_recovery_ref_bytes;
use crate::repository::git_err;

const OPERATION: &str = "bundle_create";
const V2_MAGIC: &[u8] = b"# v2 git bundle\n";
const V3_MAGIC: &[u8] = b"# v3 git bundle\n";
const SHA256_CAPABILITY: &[u8] = b"@object-format=sha256\n";
const PREREQUISITE_MARK: u8 = b'-';
const LINE_FEED: u8 = b'\n';
const FIELD_SPACE: u8 = b' ';
const MAX_SUBJECT_BYTES: usize = 1024;
const HEAD_REVISION: &str = "HEAD";
const ALL_FLAG: &str = "--all";
const BRANCHES_FLAG: &str = "--branches";
const TAGS_FLAG: &str = "--tags";
const REMOTES_FLAG: &str = "--remotes";
const TRIPLE_DOT: &str = "...";
const DOUBLE_DOT: &str = "..";
const HEADS_NAMESPACE: &str = "refs/heads/";
const TAGS_NAMESPACE: &str = "refs/tags/";
const REMOTES_NAMESPACE: &str = "refs/remotes/";
const PACKBUILDER_AUTO_THREADS: u32 = 0;

fn refused(file: &str, detail: impl Into<String>) -> Error {
    Error::BundleRefused { file: file.to_owned(), detail: detail.into() }
}

const MAX_HEADER_BYTES: usize = 1024 * 1024;
const NOT_A_BUNDLE: &str = "not a git bundle";
const SHA1_HEX_LEN: usize = 40;
const SHA256_HEX_LEN: usize = 64;

pub(crate) struct BundleHeader {
    pub(crate) prerequisites: Vec<Oid>,
    pub(crate) heads: Vec<(Vec<u8>, Oid)>,
    pub(crate) sha256: bool,
    pub(crate) pack_offset: u64,
}

fn parse_bundle_oid(hex: &str, sha256: bool, file: &str) -> Result<Oid, Error> {
    let expected_len = if sha256 { SHA256_HEX_LEN } else { SHA1_HEX_LEN };
    if hex.len() != expected_len || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(refused(file, format!("{hex} is not a valid object id for this bundle")));
    }
    let format = if sha256 { ObjectFormat::Sha256 } else { ObjectFormat::Sha1 };
    Oid::from_str_ext(hex, format)
        .map_err(|_| refused(file, format!("{hex} is not a valid object id")))
}

pub(crate) fn read_header(path: &Path, file: &str) -> Result<BundleHeader, Error> {
    let mut handle = File::open(path).map_err(|error| refused(file, error.to_string()))?;
    let mut buffer = vec![0_u8; MAX_HEADER_BYTES];
    let read = handle.read(&mut buffer).map_err(|error| refused(file, error.to_string()))?;
    buffer.truncate(read);
    let sha256 = if buffer.starts_with(V3_MAGIC) {
        true
    } else if buffer.starts_with(V2_MAGIC) {
        false
    } else {
        return Err(refused(file, NOT_A_BUNDLE));
    };
    let mut cursor = if sha256 { V3_MAGIC.len() } else { V2_MAGIC.len() };
    if sha256 && buffer.get(cursor..).is_some_and(|rest| rest.starts_with(SHA256_CAPABILITY)) {
        cursor += SHA256_CAPABILITY.len();
    }
    let mut prerequisites = Vec::new();
    let mut heads = Vec::new();
    loop {
        let rest = buffer.get(cursor..).ok_or_else(|| refused(file, NOT_A_BUNDLE))?;
        let newline = rest.iter().position(|&byte| byte == LINE_FEED).ok_or_else(|| {
            refused(file, "bundle header is not newline-terminated within the scan bound")
        })?;
        let line = &rest[..newline];
        cursor += newline + 1;
        if line.is_empty() {
            break;
        }
        if line[0] == PREREQUISITE_MARK {
            let body = &line[1..];
            let space = body.iter().position(|&byte| byte == FIELD_SPACE).unwrap_or(body.len());
            let hex = std::str::from_utf8(&body[..space])
                .map_err(|_| refused(file, "bundle prerequisite is not valid UTF-8"))?;
            prerequisites.push(parse_bundle_oid(hex, sha256, file)?);
            continue;
        }
        let space = line
            .iter()
            .position(|&byte| byte == FIELD_SPACE)
            .ok_or_else(|| refused(file, "bundle head line is missing a name"))?;
        let hex = std::str::from_utf8(&line[..space])
            .map_err(|_| refused(file, "bundle head oid is not valid UTF-8"))?;
        let oid = parse_bundle_oid(hex, sha256, file)?;
        heads.push((line[space + 1..].to_vec(), oid));
    }
    Ok(BundleHeader { prerequisites, heads, sha256, pack_offset: cursor as u64 })
}

#[derive(Default)]
struct Wanted {
    include: Vec<Oid>,
    exclude: Vec<Oid>,
    named: Vec<(Vec<u8>, Oid)>,
}

impl Wanted {
    fn merge(&mut self, other: Wanted) {
        self.include.extend(other.include);
        self.exclude.extend(other.exclude);
        self.named.extend(other.named);
    }
}

fn peel_to_commit(object: &Object<'_>, revision: &str, file: &str) -> Result<Oid, Error> {
    object
        .peel_to_commit()
        .map(|commit| commit.id())
        .map_err(|_| refused(file, format!("revision {revision} does not resolve to a commit")))
}

fn resolve_head_line(repo: &Repository, file: &str) -> Result<Option<(Oid, Vec<u8>)>, Error> {
    let head = match repo.head() {
        Ok(head) => head,
        Err(error)
            if error.code() == git2::ErrorCode::UnbornBranch
                || error.code() == git2::ErrorCode::NotFound =>
        {
            return Ok(None);
        }
        Err(error) => return Err(refused(file, format!("HEAD is unresolvable: {error}"))),
    };
    let Some(oid) = head.target() else { return Ok(None) };
    Ok(Some((oid, HEAD_REVISION.as_bytes().to_vec())))
}

fn resolve_all(repo: &Repository, file: &str) -> Result<Wanted, Error> {
    let mut wanted = Wanted::default();
    for reference in repo.references().map_err(|error| git_err(OPERATION, error))? {
        let reference = reference.map_err(|error| git_err(OPERATION, error))?;
        let name_bytes = reference.name_bytes().to_vec();
        if is_recovery_ref_bytes(&name_bytes) {
            continue;
        }
        let resolved = match reference.resolve() {
            Ok(resolved) => resolved,
            Err(error) if error.code() == git2::ErrorCode::NotFound => continue,
            Err(error) => return Err(git_err(OPERATION, error)),
        };
        let Some(oid) = resolved.target() else { continue };
        wanted.include.push(oid);
        wanted.named.push((name_bytes, oid));
    }
    if let Some((oid, name)) = resolve_head_line(repo, file)? {
        wanted.include.push(oid);
        wanted.named.push((name, oid));
    }
    Ok(wanted)
}

fn glob_pattern(namespace: &str, pattern: Option<&str>) -> String {
    match pattern {
        Some(pattern) if pattern.contains(['?', '*', '[']) => format!("{namespace}{pattern}"),
        Some(pattern) => format!("{namespace}{pattern}/*"),
        None => format!("{namespace}*"),
    }
}

fn glob_refs(
    repo: &Repository,
    namespace: &str,
    pattern: Option<&str>,
    file: &str,
) -> Result<Vec<(Vec<u8>, Oid)>, Error> {
    let glob = glob_pattern(namespace, pattern);
    let refs = repo
        .references_glob(&glob)
        .map_err(|_| refused(file, format!("unreadable ref pattern {glob}")))?;
    let mut found = Vec::new();
    for reference in refs {
        let reference = reference.map_err(|error| git_err(OPERATION, error))?;
        let Some(oid) = reference.target() else { continue };
        found.push((reference.name_bytes().to_vec(), oid));
    }
    Ok(found)
}

fn split_flag_argument<'a>(argument: &'a str, flag: &str) -> Option<Option<&'a str>> {
    if argument == flag {
        return Some(None);
    }
    argument.strip_prefix(flag).and_then(|rest| rest.strip_prefix('=')).map(Some)
}

struct Endpoint {
    tip: Oid,
    commit: Oid,
    name: Option<Vec<u8>>,
}

fn resolve_endpoint(repo: &Repository, text: &str, file: &str) -> Result<Endpoint, Error> {
    if text == HEAD_REVISION {
        let head =
            repo.head().map_err(|error| refused(file, format!("HEAD is unresolvable: {error}")))?;
        let oid = head
            .target()
            .ok_or_else(|| refused(file, "HEAD does not resolve to a direct target"))?;
        return Ok(Endpoint {
            tip: oid,
            commit: oid,
            name: Some(HEAD_REVISION.as_bytes().to_vec()),
        });
    }
    let (object, reference) = repo
        .revparse_ext(text)
        .map_err(|_| refused(file, format!("unreadable revision {text}")))?;
    let tip = object.id();
    let commit = peel_to_commit(&object, text, file)?;
    let name = reference.map(|reference| reference.name_bytes().to_vec());
    Ok(Endpoint { tip, commit, name })
}

fn non_empty_side(side: &str) -> &str {
    if side.is_empty() { HEAD_REVISION } else { side }
}

fn resolve_argument(repo: &Repository, argument: &str, file: &str) -> Result<Wanted, Error> {
    let mut wanted = Wanted::default();
    if argument == ALL_FLAG {
        return resolve_all(repo, file);
    }
    if let Some(pattern) = split_flag_argument(argument, BRANCHES_FLAG) {
        for (name, oid) in glob_refs(repo, HEADS_NAMESPACE, pattern, file)? {
            wanted.include.push(oid);
            wanted.named.push((name, oid));
        }
        return Ok(wanted);
    }
    if let Some(pattern) = split_flag_argument(argument, TAGS_FLAG) {
        for (name, oid) in glob_refs(repo, TAGS_NAMESPACE, pattern, file)? {
            wanted.include.push(oid);
            wanted.named.push((name, oid));
        }
        return Ok(wanted);
    }
    if let Some(pattern) = split_flag_argument(argument, REMOTES_FLAG) {
        for (name, oid) in glob_refs(repo, REMOTES_NAMESPACE, pattern, file)? {
            wanted.include.push(oid);
            wanted.named.push((name, oid));
        }
        return Ok(wanted);
    }
    if let Some(base) = argument.strip_suffix("^!") {
        let endpoint = resolve_endpoint(repo, base, file)?;
        let commit =
            repo.find_commit(endpoint.commit).map_err(|error| git_err(OPERATION, error))?;
        wanted.include.push(endpoint.tip);
        if let Some(name) = endpoint.name {
            wanted.named.push((name, endpoint.tip));
        }
        for parent in commit.parent_ids() {
            wanted.exclude.push(parent);
        }
        return Ok(wanted);
    }
    if let Some(base) = argument.strip_suffix("^@") {
        let endpoint = resolve_endpoint(repo, base, file)?;
        let commit =
            repo.find_commit(endpoint.commit).map_err(|error| git_err(OPERATION, error))?;
        for parent in commit.parent_ids() {
            wanted.include.push(parent);
        }
        return Ok(wanted);
    }
    if let Some(rest) = argument.strip_prefix('^') {
        let endpoint = resolve_endpoint(repo, rest, file)?;
        wanted.exclude.push(endpoint.tip);
        return Ok(wanted);
    }
    if argument.starts_with('-') {
        return Err(refused(file, format!("unsupported bundle revision argument {argument}")));
    }
    if let Some((left, right)) = argument.split_once(TRIPLE_DOT) {
        let left = resolve_endpoint(repo, non_empty_side(left), file)?;
        let right = resolve_endpoint(repo, non_empty_side(right), file)?;
        let bases = repo
            .merge_bases(left.commit, right.commit)
            .map_err(|error| git_err(OPERATION, error))?;
        wanted.include.push(left.tip);
        wanted.include.push(right.tip);
        if let Some(name) = left.name {
            wanted.named.push((name, left.tip));
        }
        if let Some(name) = right.name {
            wanted.named.push((name, right.tip));
        }
        for base in bases.iter() {
            wanted.exclude.push(*base);
        }
        return Ok(wanted);
    }
    if let Some((left, right)) = argument.split_once(DOUBLE_DOT) {
        let left = resolve_endpoint(repo, non_empty_side(left), file)?;
        let right = resolve_endpoint(repo, non_empty_side(right), file)?;
        wanted.include.push(right.tip);
        wanted.exclude.push(left.tip);
        if let Some(name) = right.name {
            wanted.named.push((name, right.tip));
        }
        return Ok(wanted);
    }
    let endpoint = resolve_endpoint(repo, argument, file)?;
    wanted.include.push(endpoint.tip);
    if let Some(name) = endpoint.name {
        wanted.named.push((name, endpoint.tip));
    }
    Ok(wanted)
}

fn resolve_revisions(repo: &Repository, revisions: &[String], file: &str) -> Result<Wanted, Error> {
    let mut wanted = Wanted::default();
    for revision in revisions {
        wanted.merge(resolve_argument(repo, revision, file)?);
    }
    Ok(wanted)
}

fn reachable_closure(
    repo: &Repository,
    roots: &[Oid],
    shallow: &HashSet<Oid>,
) -> Result<(HashSet<Oid>, HashSet<Oid>), Error> {
    let mut walker = Walker::new(repo, shallow.clone());
    for root in roots {
        walker.enqueue(*root)?;
    }
    walker.drain(&|| Ok(()))?;
    Ok(walker.into_reachable_commits())
}

fn ref_lines(
    named: &[(Vec<u8>, Oid)],
    pack_objects: &HashSet<Oid>,
    file: &str,
) -> Result<Vec<(Vec<u8>, Oid)>, Error> {
    let mut heads: Vec<(Vec<u8>, Oid)> = Vec::new();
    let mut head_line: Option<(Vec<u8>, Oid)> = None;
    for (name, oid) in named {
        if !pack_objects.contains(oid) {
            continue;
        }
        if name.as_slice() == HEAD_REVISION.as_bytes() {
            head_line.get_or_insert_with(|| (name.clone(), *oid));
            continue;
        }
        heads.push((name.clone(), *oid));
    }
    heads.sort();
    heads.dedup();
    if let Some(head_line) = head_line {
        heads.push(head_line);
    }
    if heads.is_empty() {
        return Err(refused(file, "no ref in the repository points at a requested revision"));
    }
    Ok(heads)
}

fn prerequisite_lines(
    repo: &Repository,
    pack_commits: &HashSet<Oid>,
    excluded: &HashSet<Oid>,
) -> Result<Vec<Oid>, Error> {
    let mut boundary = HashSet::new();
    for oid in pack_commits {
        let commit = repo.find_commit(*oid).map_err(|error| git_err(OPERATION, error))?;
        for parent in commit.parent_ids() {
            if excluded.contains(&parent) {
                boundary.insert(parent);
            }
        }
    }
    let mut ordered: Vec<Oid> = boundary.into_iter().collect();
    ordered.sort_by_key(|oid| oid.to_string());
    Ok(ordered)
}

fn truncated_subject(repo: &Repository, oid: Oid) -> Result<String, Error> {
    let commit = repo.find_commit(oid).map_err(|error| git_err(OPERATION, error))?;
    let Some(subject) = commit.summary().map_err(|error| git_err(OPERATION, error))? else {
        return Ok(String::new());
    };
    let mut bytes = subject.as_bytes();
    if bytes.len() > MAX_SUBJECT_BYTES {
        bytes = &bytes[..MAX_SUBJECT_BYTES];
        while !bytes.is_empty() && std::str::from_utf8(bytes).is_err() {
            bytes = &bytes[..bytes.len() - 1];
        }
    }
    Ok(String::from_utf8_lossy(bytes).into_owned())
}

fn write_header(
    destination: &mut File,
    repo: &Repository,
    prerequisites: &[Oid],
    heads: &[(Vec<u8>, Oid)],
    file: &str,
) -> Result<(), Error> {
    let sha256 = repo.object_format() == ObjectFormat::Sha256;
    let mut header = Vec::new();
    header.extend_from_slice(if sha256 { V3_MAGIC } else { V2_MAGIC });
    if sha256 {
        header.extend_from_slice(SHA256_CAPABILITY);
    }
    for oid in prerequisites {
        let subject = truncated_subject(repo, *oid)?;
        header.push(PREREQUISITE_MARK);
        header.extend_from_slice(oid.to_string().as_bytes());
        header.push(FIELD_SPACE);
        header.extend_from_slice(subject.as_bytes());
        header.push(LINE_FEED);
    }
    for (name, oid) in heads {
        header.extend_from_slice(oid.to_string().as_bytes());
        header.push(FIELD_SPACE);
        header.extend_from_slice(name);
        header.push(LINE_FEED);
    }
    header.push(LINE_FEED);
    destination.write_all(&header).map_err(|error| refused(file, error.to_string()))
}

fn write_pack(
    destination: &mut File,
    repo: &Repository,
    objects: &HashSet<Oid>,
    file: &str,
) -> Result<(), Error> {
    let mut builder = repo.packbuilder().map_err(|error| git_err(OPERATION, error))?;
    builder.set_threads(PACKBUILDER_AUTO_THREADS);
    for oid in objects {
        builder.insert_object(*oid, None).map_err(|error| git_err(OPERATION, error))?;
    }
    let mut write_error: Option<Error> = None;
    let streamed = builder.foreach(|chunk| match destination.write_all(chunk) {
        Ok(()) => true,
        Err(error) => {
            write_error = Some(refused(file, error.to_string()));
            false
        }
    });
    if let Some(error) = write_error {
        return Err(error);
    }
    streamed.map_err(|error| git_err(OPERATION, error))
}

const INDEXER_MODE: u32 = 0o644;
const INDEXER_READ_CHUNK: usize = 65_536;

pub(crate) fn index_pack(
    repo: &Repository,
    path: &Path,
    pack_offset: u64,
    destination_dir: &Path,
    file: &str,
) -> Result<(), Error> {
    use std::io::{Seek, SeekFrom};
    let mut handle = File::open(path).map_err(|error| refused(file, error.to_string()))?;
    handle.seek(SeekFrom::Start(pack_offset)).map_err(|error| refused(file, error.to_string()))?;
    std::fs::create_dir_all(destination_dir).map_err(|error| refused(file, error.to_string()))?;
    let odb = repo.odb().map_err(|error| git_err(OPERATION, error))?;
    let format = repo.object_format();
    let mut indexer =
        git2::Indexer::new_ext(Some(&odb), destination_dir, INDEXER_MODE, true, format)
            .map_err(|error| refused(file, error.to_string()))?;
    let mut buffer = [0_u8; INDEXER_READ_CHUNK];
    loop {
        let read = handle.read(&mut buffer).map_err(|error| refused(file, error.to_string()))?;
        if read == 0 {
            break;
        }
        indexer.write(&buffer[..read]).map_err(|error| refused(file, error.to_string()))?;
    }
    let name = indexer.commit().map_err(|error| refused(file, error.to_string()))?;
    sync_new_pack_files(destination_dir, &name, file)
}

fn sync_new_pack_files(directory: &Path, name: &str, file: &str) -> Result<(), Error> {
    for extension in ["pack", "idx"] {
        let path = directory.join(format!("pack-{name}.{extension}"));
        let handle = File::open(&path).map_err(|error| refused(file, error.to_string()))?;
        handle.sync_all().map_err(|error| refused(file, error.to_string()))?;
    }
    let directory_handle =
        File::open(directory).map_err(|error| refused(file, error.to_string()))?;
    directory_handle.sync_all().map_err(|error| refused(file, error.to_string()))
}

pub(crate) fn create(
    repo: &Repository,
    request: &BundleCreateRequest,
    destination: &Path,
) -> Result<(), Error> {
    let file = &request.file;
    let wanted = if request.all {
        resolve_all(repo, file)?
    } else {
        resolve_revisions(repo, &request.revisions, file)?
    };
    let shallow = shallow_boundaries(repo)?;
    let (excluded_objects, excluded_commits) = reachable_closure(repo, &wanted.exclude, &shallow)?;
    let (included_objects, included_commits) = reachable_closure(repo, &wanted.include, &shallow)?;
    let pack_objects: HashSet<Oid> =
        included_objects.difference(&excluded_objects).copied().collect();
    let pack_commits: HashSet<Oid> =
        included_commits.difference(&excluded_commits).copied().collect();
    if pack_commits.is_empty() {
        return Err(refused(file, "revision selection produced no commits to bundle"));
    }
    let heads = ref_lines(&wanted.named, &pack_objects, file)?;
    let prerequisites = prerequisite_lines(repo, &pack_commits, &excluded_objects)?;
    let mut write_error: Option<Error> = None;
    let outcome = crate::atomic_write::publish_streamed(destination, true, |destination_file| {
        if let Err(error) = write_header(destination_file, repo, &prerequisites, &heads, file) {
            write_error = Some(error);
            return Err(std::io::Error::other("bundle header write failed"));
        }
        if let Err(error) = write_pack(destination_file, repo, &pack_objects, file) {
            write_error = Some(error);
            return Err(std::io::Error::other("bundle pack write failed"));
        }
        Ok(())
    });
    if let Some(error) = write_error {
        return Err(error);
    }
    outcome.map_err(|error| refused(file, error.to_string()))
}
