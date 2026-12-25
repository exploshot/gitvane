use std::collections::HashSet;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use git2::{Commit, Object, ObjectFormat, ObjectType, Oid, Reference, References, Repository};
use shared_errors::Error;
use shared_types::BundleCreateRequest;

use crate::atomic_write::sync_file;
use crate::purge_repack::{Walker, is_partial_clone, settle_pack};
use crate::ref_ledger::is_recovery_ref_bytes;
use crate::repository::git_err;

const OPERATION: &str = "bundle";
const V2_MAGIC: &[u8] = b"# v2 git bundle\n";
const V3_MAGIC: &[u8] = b"# v3 git bundle\n";
const SHA256_CAPABILITY: &[u8] = b"@object-format=sha256\n";
const PREREQUISITE_MARK: u8 = b'-';
const LINE_FEED: u8 = b'\n';
const FIELD_SPACE: u8 = b' ';
const MAX_SUBJECT_BYTES: usize = 1024;
const HEAD_REVISION: &str = "HEAD";
const ALL_FLAG: &str = "--all";
const REF_FLAGS: [(&str, &str); 3] =
    [("--branches", "refs/heads/"), ("--tags", "refs/tags/"), ("--remotes", "refs/remotes/")];
const TRIPLE_DOT: &str = "...";
const DOUBLE_DOT: &str = "..";
const CURRENT_DIRECTORY: &str = ".";
#[cfg(unix)]
const NEW_BUNDLE_MODE: u32 = 0o666;
const PACKBUILDER_AUTO_THREADS: u32 = 0;

fn publish_new(
    path: &Path,
    write: impl FnOnce(&mut File) -> std::io::Result<()>,
) -> std::io::Result<()> {
    let parent = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new(CURRENT_DIRECTORY),
    };
    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    builder.permissions(std::fs::Permissions::from_mode(NEW_BUNDLE_MODE));
    let mut temporary = builder.tempfile_in(parent)?;
    write(temporary.as_file_mut())?;
    sync_file(temporary.as_file())?;
    temporary.persist_noclobber(path).map_err(|error| error.error)?;
    #[cfg(unix)]
    sync_file(&File::open(parent)?)?;
    Ok(())
}

pub(crate) fn refused(file: &str, detail: impl Into<String>) -> Error {
    Error::BundleRefused { file: file.to_owned(), detail: detail.into() }
}

pub(crate) fn refusal(file: &str, error: Error) -> Error {
    match error {
        Error::HistoryPurgeRefused { reason } => refused(file, reason),
        refusal @ Error::BundleRefused { .. } => refusal,
        other => refused(file, other.to_string()),
    }
}

const MAX_HEADER_BYTES: usize = 256 * 1024 * 1024;
const MAX_HEADER_LINE_BYTES: usize = 1024 * 1024;
const NOT_A_BUNDLE: &str = "not a git bundle";
const SHA1_HEX_LEN: usize = 40;
const SHA256_HEX_LEN: usize = 64;

pub(crate) struct BundleHeader {
    pub(crate) prerequisites: Vec<Oid>,
    pub(crate) heads: Vec<(String, Oid)>,
    pub(crate) sha256: bool,
    pub(crate) pack_offset: u64,
}

pub(crate) fn parse_bundle_oid(hex: &str, sha256: bool, file: &str) -> Result<Oid, Error> {
    let expected_len = if sha256 { SHA256_HEX_LEN } else { SHA1_HEX_LEN };
    if hex.len() != expected_len || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(refused(file, format!("{hex} is not a valid object id for this bundle")));
    }
    let format = if sha256 { ObjectFormat::Sha256 } else { ObjectFormat::Sha1 };
    Oid::from_str_ext(hex, format)
        .map_err(|_| refused(file, format!("{hex} is not a valid object id")))
}

fn read_header_line(
    reader: &mut impl BufRead,
    total: &mut usize,
    file: &str,
) -> Result<Vec<u8>, Error> {
    let mut line = Vec::new();
    let read = reader
        .take((MAX_HEADER_LINE_BYTES + 1) as u64)
        .read_until(LINE_FEED, &mut line)
        .map_err(|error| refused(file, error.to_string()))?;
    *total += read;
    if read == 0
        || read > MAX_HEADER_LINE_BYTES
        || *total > MAX_HEADER_BYTES
        || line.pop() != Some(LINE_FEED)
    {
        return Err(refused(file, "bundle header exceeds its bound or is not newline-terminated"));
    }
    Ok(line)
}

pub(crate) fn read_header(path: &Path, file: &str) -> Result<BundleHeader, Error> {
    let mut reader =
        BufReader::new(File::open(path).map_err(|error| refused(file, error.to_string()))?);
    let mut cursor = 0;
    let magic = read_header_line(&mut reader, &mut cursor, file)?;
    let v3 = magic == &V3_MAGIC[..V3_MAGIC.len() - 1];
    if !v3 && magic != &V2_MAGIC[..V2_MAGIC.len() - 1] {
        return Err(refused(file, NOT_A_BUNDLE));
    }
    let mut sha256 = false;
    let mut prerequisites = Vec::new();
    let mut heads = Vec::new();
    loop {
        let line = read_header_line(&mut reader, &mut cursor, file)?;
        if line.is_empty() {
            break;
        }
        if line.starts_with(b"@") {
            match line.as_slice() {
                b"@object-format=sha256" if v3 => sha256 = true,
                b"@object-format=sha1" if v3 => sha256 = false,
                _ => return Err(refused(file, "unsupported bundle capability")),
            }
            continue;
        }
        if line[0] == PREREQUISITE_MARK {
            let body = &line[1..];
            let space = match body.iter().position(|&byte| byte == FIELD_SPACE) {
                Some(space) => space,
                None => body.len(),
            };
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
        heads.push((validated_head_name(&line[space + 1..], file)?, oid));
    }
    Ok(BundleHeader { prerequisites, heads, sha256, pack_offset: cursor as u64 })
}

fn validated_head_name(name: &[u8], file: &str) -> Result<String, Error> {
    let name =
        std::str::from_utf8(name).map_err(|_| refused(file, "bundle head is not valid UTF-8"))?;
    if !Reference::is_valid_name(name) {
        return Err(refused(file, format!("invalid bundle head {name}")));
    }
    Ok(name.to_owned())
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

    fn add(&mut self, name: Option<Vec<u8>>, tip: Oid) {
        self.include.push(tip);
        self.named.extend(name.map(|name| (name, tip)));
    }
}

struct ListedRef {
    name: Vec<u8>,
    resolved_name: Vec<u8>,
    tip: Oid,
}

fn listed_refs(references: References<'_>) -> Result<Vec<ListedRef>, Error> {
    let mut listed = Vec::new();
    for reference in references {
        let reference = reference.map_err(|error| git_err(OPERATION, error))?;
        let resolved = match reference.resolve() {
            Ok(resolved) => resolved,
            Err(error) if error.code() == git2::ErrorCode::NotFound => continue,
            Err(error) => return Err(git_err(OPERATION, error)),
        };
        listed.extend(resolved.target().map(|tip| ListedRef {
            name: reference.name_bytes().to_vec(),
            resolved_name: resolved.name_bytes().to_vec(),
            tip,
        }));
    }
    listed.sort_by(|left, right| left.name.cmp(&right.name));
    Ok(listed)
}

pub(crate) fn head_target(repo: &Repository) -> Result<Option<Oid>, Error> {
    match repo.head() {
        Ok(head) => Ok(head.target()),
        Err(error)
            if matches!(
                error.code(),
                git2::ErrorCode::UnbornBranch | git2::ErrorCode::NotFound
            ) =>
        {
            Ok(None)
        }
        Err(error) => Err(git_err(OPERATION, error)),
    }
}

fn resolve_all(repo: &Repository) -> Result<Wanted, Error> {
    let mut wanted = Wanted::default();
    for listed in listed_refs(repo.references().map_err(|error| git_err(OPERATION, error))?)? {
        if !is_recovery_ref_bytes(&listed.name) {
            wanted.add(Some(listed.name), listed.tip);
        }
    }
    if let Some(tip) = head_target(repo)? {
        wanted.add(Some(HEAD_REVISION.as_bytes().to_vec()), tip);
    }
    Ok(wanted)
}

fn glob_pattern(namespace: &str, pattern: Option<&str>) -> String {
    match pattern {
        Some(pattern) if pattern.contains(['?', '*', '[']) => format!("{namespace}{pattern}"),
        Some(pattern) => format!("{namespace}{}/*", pattern.trim_end_matches('/')),
        None => format!("{namespace}*"),
    }
}

fn split_flag_argument<'a>(argument: &'a str, flag: &str) -> Option<Option<&'a str>> {
    if argument == flag {
        return Some(None);
    }
    argument.strip_prefix(flag).and_then(|rest| rest.strip_prefix('=')).map(Some)
}

struct Endpoint {
    tip: Oid,
    name: Option<Vec<u8>>,
}

fn resolve_endpoint(repo: &Repository, text: &str, file: &str) -> Result<Endpoint, Error> {
    if text == HEAD_REVISION {
        let tip =
            head_target(repo)?.ok_or_else(|| refused(file, "HEAD does not point at a commit"))?;
        return Ok(Endpoint { tip, name: Some(HEAD_REVISION.as_bytes().to_vec()) });
    }
    let (object, reference) = repo
        .revparse_ext(text)
        .map_err(|_| refused(file, format!("unreadable revision {text}")))?;
    let name = reference.map(|reference| reference.name_bytes().to_vec());
    Ok(Endpoint { tip: object.id(), name })
}

fn commit_of<'repo>(
    repo: &'repo Repository,
    endpoint: &Endpoint,
    revision: &str,
    file: &str,
) -> Result<Commit<'repo>, Error> {
    repo.find_object(endpoint.tip, None)
        .and_then(|object| object.peel_to_commit())
        .map_err(|_| refused(file, format!("revision {revision} does not resolve to a commit")))
}

fn non_empty_side(side: &str) -> &str {
    if side.is_empty() { HEAD_REVISION } else { side }
}

fn resolve_argument(repo: &Repository, argument: &str, file: &str) -> Result<Wanted, Error> {
    let mut wanted = Wanted::default();
    if argument == ALL_FLAG {
        return resolve_all(repo);
    }
    for (flag, namespace) in REF_FLAGS {
        if let Some(pattern) = split_flag_argument(argument, flag) {
            let glob = glob_pattern(namespace, pattern);
            let references = repo
                .references_glob(&glob)
                .map_err(|_| refused(file, format!("unreadable ref pattern {glob}")))?;
            for listed in listed_refs(references)? {
                wanted.add(Some(listed.resolved_name), listed.tip);
            }
            return Ok(wanted);
        }
    }
    if let Some(base) = argument.strip_suffix("^!") {
        let endpoint = resolve_endpoint(repo, base, file)?;
        wanted.exclude.extend(commit_of(repo, &endpoint, base, file)?.parent_ids());
        wanted.add(endpoint.name, endpoint.tip);
        return Ok(wanted);
    }
    if let Some(base) = argument.strip_suffix("^@") {
        let endpoint = resolve_endpoint(repo, base, file)?;
        for parent in commit_of(repo, &endpoint, base, file)?.parent_ids() {
            wanted.add(endpoint.name.clone(), parent);
        }
        return Ok(wanted);
    }
    if let Some(rest) = argument.strip_prefix('^') {
        wanted.exclude.push(resolve_endpoint(repo, rest, file)?.tip);
        return Ok(wanted);
    }
    if argument.starts_with('-') {
        return Err(refused(file, format!("unsupported bundle revision argument {argument}")));
    }
    if let Some((left, right)) = argument.split_once(TRIPLE_DOT) {
        let (left_text, right_text) = (non_empty_side(left), non_empty_side(right));
        let left = resolve_endpoint(repo, left_text, file)?;
        let right = resolve_endpoint(repo, right_text, file)?;
        let bases = match repo.merge_bases(
            commit_of(repo, &left, left_text, file)?.id(),
            commit_of(repo, &right, right_text, file)?.id(),
        ) {
            Ok(bases) => bases.to_vec(),
            Err(error) if error.code() == git2::ErrorCode::NotFound => Vec::new(),
            Err(error) => return Err(git_err(OPERATION, error)),
        };
        wanted.exclude.extend(bases);
        wanted.add(left.name, left.tip);
        wanted.add(right.name, right.tip);
        return Ok(wanted);
    }
    if let Some((left, right)) = argument.split_once(DOUBLE_DOT) {
        wanted.exclude.push(resolve_endpoint(repo, non_empty_side(left), file)?.tip);
        let right = resolve_endpoint(repo, non_empty_side(right), file)?;
        wanted.add(right.name, right.tip);
        return Ok(wanted);
    }
    let endpoint = resolve_endpoint(repo, argument, file)?;
    wanted.add(endpoint.name, endpoint.tip);
    Ok(wanted)
}

fn resolve_revisions(repo: &Repository, revisions: &[String], file: &str) -> Result<Wanted, Error> {
    let mut wanted = Wanted::default();
    for revision in revisions {
        wanted.merge(resolve_argument(repo, revision, file)?);
    }
    Ok(wanted)
}

pub(crate) fn tag_chain(repo: &Repository, tip: Oid) -> Result<(Vec<Oid>, Object<'_>), Error> {
    let mut tags = Vec::new();
    let mut object = repo.find_object(tip, None).map_err(|error| git_err(OPERATION, error))?;
    while object.kind() == Some(ObjectType::Tag) {
        tags.push(object.id());
        let tag = repo.find_tag(object.id()).map_err(|error| git_err(OPERATION, error))?;
        object = tag.target().map_err(|error| git_err(OPERATION, error))?;
    }
    Ok((tags, object))
}

pub(crate) fn peeled_commit(repo: &Repository, tip: Oid) -> Result<Option<Oid>, Error> {
    let (_, target) = tag_chain(repo, tip)?;
    Ok((target.kind() == Some(ObjectType::Commit)).then(|| target.id()))
}

pub(crate) fn selected_commits(
    repo: &Repository,
    include: &[Oid],
    exclude: &[Oid],
) -> Result<HashSet<Oid>, Error> {
    let mut walk = repo.revwalk().map_err(|error| git_err(OPERATION, error))?;
    for tip in include {
        if let Some(commit) = peeled_commit(repo, *tip)? {
            walk.push(commit).map_err(|error| git_err(OPERATION, error))?;
        }
    }
    for tip in exclude {
        if let Some(commit) = peeled_commit(repo, *tip)? {
            walk.hide(commit).map_err(|error| git_err(OPERATION, error))?;
        }
    }
    walk.map(|oid| oid.map_err(|error| git_err(OPERATION, error))).collect()
}

fn selected_objects(repo: &Repository, wanted: &Wanted) -> Result<(HashSet<Oid>, Vec<Oid>), Error> {
    let commits = selected_commits(repo, &wanted.include, &wanted.exclude)?;
    let mut boundary = HashSet::new();
    let mut selected = Walker::new(repo, HashSet::new());
    let mut excluded = Walker::with_partial_clone(repo, HashSet::new(), true);
    for oid in &commits {
        let commit = repo.find_commit(*oid).map_err(|error| git_err(OPERATION, error))?;
        selected.enqueue(commit.tree_id())?;
        boundary.extend(commit.parent_ids().filter(|parent| !commits.contains(parent)));
    }
    for oid in &boundary {
        let commit = repo.find_commit(*oid).map_err(|error| git_err(OPERATION, error))?;
        excluded.enqueue(commit.tree_id())?;
    }
    let (mut tags, mut excluded_tags) = (HashSet::new(), HashSet::new());
    for (tips, chain, walker) in [
        (&wanted.include, &mut tags, &mut selected),
        (&wanted.exclude, &mut excluded_tags, &mut excluded),
    ] {
        for tip in tips {
            let (tag_ids, target) = tag_chain(repo, *tip)?;
            chain.extend(tag_ids);
            if target.kind() != Some(ObjectType::Commit) {
                walker.enqueue(target.id())?;
            }
        }
        walker.drain(&|| Ok(()))?;
    }
    let (mut objects, _) = selected.into_reachable_commits();
    let (excluded, _) = excluded.into_reachable_commits();
    objects.extend(tags);
    objects.retain(|oid| !excluded.contains(oid) && !excluded_tags.contains(oid));
    objects.extend(commits);
    let mut prerequisites: Vec<Oid> = boundary.into_iter().collect();
    prerequisites.sort_unstable();
    Ok((objects, prerequisites))
}

fn ref_lines(
    named: Vec<(Vec<u8>, Oid)>,
    pack_objects: &HashSet<Oid>,
    file: &str,
) -> Result<Vec<(String, Oid)>, Error> {
    let mut listed = HashSet::new();
    let mut heads = Vec::new();
    for (name, oid) in named {
        if pack_objects.contains(&oid) && listed.insert(name.clone()) {
            heads.push((validated_head_name(&name, file)?, oid));
        }
    }
    if heads.is_empty() {
        return Err(refused(file, "no ref in the repository points at a requested revision"));
    }
    Ok(heads)
}

fn truncated_subject(repo: &Repository, oid: Oid) -> Result<Vec<u8>, Error> {
    let commit = repo.find_commit(oid).map_err(|error| git_err(OPERATION, error))?;
    Ok(commit.summary_bytes().into_iter().flatten().take(MAX_SUBJECT_BYTES).copied().collect())
}

fn encode_header(
    repo: &Repository,
    prerequisites: &[Oid],
    heads: &[(String, Oid)],
    file: &str,
) -> Result<Vec<u8>, Error> {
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
        header.extend_from_slice(&subject);
        header.push(LINE_FEED);
    }
    for (name, oid) in heads {
        if name.len() + SHA256_HEX_LEN + 2 > MAX_HEADER_LINE_BYTES {
            return Err(refused(file, "bundle head exceeds line bound"));
        }
        header.extend_from_slice(oid.to_string().as_bytes());
        header.push(FIELD_SPACE);
        header.extend_from_slice(name.as_bytes());
        header.push(LINE_FEED);
    }
    header.push(LINE_FEED);
    if header.len() > MAX_HEADER_BYTES {
        return Err(refused(file, "bundle header exceeds its bound"));
    }
    Ok(header)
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

const INDEXER_MODE: u32 = 0o444;
const INDEXER_READ_CHUNK: usize = 65_536;

pub(crate) fn index_pack(
    repo: &Repository,
    path: &Path,
    pack_offset: u64,
    destination_dir: &Path,
    file: &str,
) -> Result<String, Error> {
    use std::io::{Seek, SeekFrom};
    let mut handle = File::open(path).map_err(|error| refused(file, error.to_string()))?;
    handle.seek(SeekFrom::Start(pack_offset)).map_err(|error| refused(file, error.to_string()))?;
    std::fs::create_dir_all(destination_dir).map_err(|error| refused(file, error.to_string()))?;
    let odb = repo.odb().map_err(|error| git_err(OPERATION, error))?;
    let format = repo.object_format();
    let verify = !is_partial_clone(repo)?;
    let mut indexer =
        git2::Indexer::new_ext(Some(&odb), destination_dir, INDEXER_MODE, verify, format)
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
    settle_pack(repo, &destination_dir.join(format!("pack-{name}")))?;
    Ok(name)
}

pub(crate) fn create(
    repo: &Repository,
    request: &BundleCreateRequest,
    destination: &Path,
) -> Result<BundleHeader, Error> {
    let file = &request.file;
    let mut wanted = Wanted::default();
    if request.all {
        wanted.merge(resolve_all(repo)?);
    }
    wanted.merge(resolve_revisions(repo, &request.revisions, file)?);
    let (pack_objects, prerequisites) =
        selected_objects(repo, &wanted).map_err(|error| refusal(file, error))?;
    let heads = ref_lines(wanted.named, &pack_objects, file)?;
    let header = encode_header(repo, &prerequisites, &heads, file)?;
    let mut write_error: Option<Error> = None;
    let outcome = publish_new(destination, |destination_file| {
        destination_file.write_all(&header)?;
        if let Err(error) = write_pack(destination_file, repo, &pack_objects, file) {
            write_error = Some(error);
            return Err(std::io::Error::other("bundle pack write failed"));
        }
        Ok(())
    });
    if let Some(error) = write_error {
        return Err(error);
    }
    outcome.map_err(|error| refused(file, error.to_string()))?;
    Ok(BundleHeader {
        prerequisites,
        heads,
        sha256: repo.object_format() == ObjectFormat::Sha256,
        pack_offset: header.len() as u64,
    })
}
