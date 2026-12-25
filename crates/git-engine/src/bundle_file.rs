use std::collections::HashSet;
use std::fs::File;
use std::io::Write;
use std::path::Path;

use git2::{Object, ObjectFormat, Oid, Repository};
use shared_errors::Error;
use shared_types::BundleCreateRequest;

use crate::purge_repack::{Walker, shallow_boundaries};
use crate::ref_ledger::is_recovery_ref;
use crate::repository::git_err;

const OPERATION: &str = "bundle_create";
const V2_MAGIC: &[u8] = b"# v2 git bundle\n";
const V3_MAGIC: &[u8] = b"# v3 git bundle\n";
const SHA256_CAPABILITY: &[u8] = b"@object-format=sha256\n";
const PREREQUISITE_MARK: u8 = b'-';
const LINE_FEED: u8 = b'\n';
const FIELD_SPACE: u8 = b' ';
const MAX_SUBJECT_BYTES: usize = 1024;

fn refused(file: &str, detail: impl Into<String>) -> Error {
    Error::BundleRefused { file: file.to_owned(), detail: detail.into() }
}

struct Wanted {
    include: Vec<Oid>,
    exclude: Vec<Oid>,
}

fn peel_to_commit(object: &Object<'_>, revision: &str, file: &str) -> Result<Oid, Error> {
    object
        .peel_to_commit()
        .map(|commit| commit.id())
        .map_err(|_| refused(file, format!("revision {revision} does not resolve to a commit")))
}

fn resolve_all(repo: &Repository, file: &str) -> Result<Wanted, Error> {
    let mut include = Vec::new();
    for reference in repo.references().map_err(|error| git_err(OPERATION, error))? {
        let reference = reference.map_err(|error| git_err(OPERATION, error))?;
        let name = reference.name().map_err(|error| {
            refused(file, format!("reference name is not valid UTF-8: {error}"))
        })?;
        if is_recovery_ref(name) {
            continue;
        }
        let Some(oid) = reference.target() else { continue };
        include.push(oid);
    }
    match repo.head() {
        Ok(head) if !head.is_branch() => {
            if let Some(oid) = head.target() {
                include.push(oid);
            }
        }
        Ok(_) | Err(_) => {}
    }
    Ok(Wanted { include, exclude: Vec::new() })
}

fn resolve_revisions(repo: &Repository, revisions: &[String], file: &str) -> Result<Wanted, Error> {
    let mut include = Vec::new();
    let mut exclude = Vec::new();
    for revision in revisions {
        let revspec = repo
            .revparse(revision)
            .map_err(|_| refused(file, format!("unreadable revision {revision}")))?;
        if let Some(from) = revspec.from() {
            exclude.push(peel_to_commit(from, revision, file)?);
        }
        let Some(to) = revspec.to() else {
            return Err(refused(file, format!("revision {revision} resolves to nothing")));
        };
        include.push(peel_to_commit(to, revision, file)?);
    }
    Ok(Wanted { include, exclude })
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
    repo: &Repository,
    include: &HashSet<Oid>,
    file: &str,
) -> Result<Vec<(String, Oid)>, Error> {
    let mut heads = Vec::new();
    for reference in repo.references().map_err(|error| git_err(OPERATION, error))? {
        let reference = reference.map_err(|error| git_err(OPERATION, error))?;
        let name = reference
            .name()
            .map_err(|error| refused(file, format!("reference name is not valid UTF-8: {error}")))?
            .to_owned();
        if is_recovery_ref(&name) {
            continue;
        }
        let Some(oid) = reference.target() else { continue };
        if include.contains(&oid) {
            heads.push((name, oid));
        }
    }
    heads.sort_by(|left, right| left.0.cmp(&right.0));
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
    let subject = match commit.summary().map_err(|error| git_err(OPERATION, error))? {
        Some(subject) => subject,
        None => "",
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
    heads: &[(String, Oid)],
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
        header.extend_from_slice(name.as_bytes());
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
    for oid in objects {
        builder.insert_object(*oid, None).map_err(|error| git_err(OPERATION, error))?;
    }
    let mut buffer = git2::Buf::new();
    builder.write_buf(&mut buffer).map_err(|error| git_err(OPERATION, error))?;
    destination.write_all(&buffer).map_err(|error| refused(file, error.to_string()))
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
    let heads = ref_lines(repo, &pack_objects, file)?;
    let prerequisites = prerequisite_lines(repo, &pack_commits, &excluded_objects)?;
    let mut destination_file =
        File::create(destination).map_err(|error| refused(file, error.to_string()))?;
    write_header(&mut destination_file, repo, &prerequisites, &heads, file)?;
    write_pack(&mut destination_file, repo, &pack_objects, file)?;
    destination_file.sync_all().map_err(|error| refused(file, error.to_string()))
}
