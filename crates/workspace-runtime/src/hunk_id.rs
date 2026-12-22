use serde::Serialize;
use sha2::{Digest, Sha256};
use shared_errors::Error;
use shared_types::{DiffFile, DiffHunk, DiffLine, DiffLineOrigin, HunkSelection};

const DIGEST_BYTES: usize = 8;
const DIGEST_HEX_LEN: usize = DIGEST_BYTES * 2;
const MISSING_PATH: &str = "diff file has no path";
const MISSING_SELECTION: &str = "diff hunk has no staging selection";

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HunkEntry {
    pub id: String,
    pub path: String,
    pub index: usize,
    pub header: String,
    pub old_start: u32,
    pub old_lines: u32,
    pub new_start: u32,
    pub new_lines: u32,
}

pub struct ParsedHunkId<'a> {
    pub path: &'a str,
    pub index: usize,
    change_digest: &'a str,
}

pub fn parse_hunk_id(id: &str) -> Result<ParsedHunkId<'_>, Error> {
    let (prefix, digest) = id.rsplit_once(':').ok_or(Error::HunkIdInvalid)?;
    let (path, index_text) = prefix.rsplit_once(':').ok_or(Error::HunkIdInvalid)?;
    let (snapshot_digest, change_digest) = digest.split_once('.').ok_or(Error::HunkIdInvalid)?;
    if path.is_empty()
        || index_text.is_empty()
        || !index_text.bytes().all(|byte| byte.is_ascii_digit())
        || (index_text.starts_with('0') && index_text != "0")
        || !valid_digest(snapshot_digest)
        || !valid_digest(change_digest)
    {
        return Err(Error::HunkIdInvalid);
    }
    let index = index_text.parse::<usize>().map_err(|_| Error::HunkIdInvalid)?;
    Ok(ParsedHunkId { path, index, change_digest })
}

fn valid_digest(digest: &str) -> bool {
    digest.len() == DIGEST_HEX_LEN
        && digest.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

pub fn list_hunks(files: &[DiffFile]) -> Result<Vec<HunkEntry>, Error> {
    let mut entries = Vec::new();
    for file in files {
        let path = file_path(file)?;
        for (index, hunk) in file.hunks.iter().enumerate() {
            entries.push(HunkEntry {
                id: hunk_id(path, index, hunk),
                path: path.to_owned(),
                index,
                header: hunk.header.clone(),
                old_start: hunk.old_start,
                old_lines: hunk.old_lines,
                new_start: hunk.new_start,
                new_lines: hunk.new_lines,
            });
        }
    }
    Ok(entries)
}

pub fn resolve_selection(id: &str, file: &DiffFile) -> Result<HunkSelection, Error> {
    let hunk = resolve_hunk(id, file)?;
    hunk.selection.clone().ok_or_else(|| Error::Diff { detail: MISSING_SELECTION.to_owned() })
}

pub fn resolve_hunk<'a>(id: &str, file: &'a DiffFile) -> Result<&'a DiffHunk, Error> {
    let parsed = parse_hunk_id(id)?;
    if parsed.path != file_path(file)? {
        return Err(Error::HunkIdStale { id: id.to_owned() });
    }
    let hunk =
        file.hunks.get(parsed.index).ok_or_else(|| Error::HunkIdStale { id: id.to_owned() })?;
    if hunk_id(parsed.path, parsed.index, hunk) != id {
        return Err(Error::HunkIdStale { id: id.to_owned() });
    }
    Ok(hunk)
}

pub fn resolve_refreshed_selection(id: &str, file: &DiffFile) -> Result<HunkSelection, Error> {
    let parsed = parse_hunk_id(id)?;
    if file.binary || parsed.path != file_path(file)? {
        return Err(Error::HunkIdStale { id: id.to_owned() });
    }
    let mut matches = file.hunks.iter().filter(|hunk| change_digest(hunk) == parsed.change_digest);
    let matched = matches.next().ok_or_else(|| Error::HunkIdStale { id: id.to_owned() })?;
    if matches.next().is_some() {
        return Err(Error::HunkIdStale { id: id.to_owned() });
    }
    matched.selection.clone().ok_or_else(|| Error::HunkIdStale { id: id.to_owned() })
}

fn file_path(file: &DiffFile) -> Result<&str, Error> {
    file.new_path
        .as_deref()
        .or(file.old_path.as_deref())
        .ok_or_else(|| Error::Diff { detail: MISSING_PATH.to_owned() })
}

fn hunk_id(path: &str, index: usize, hunk: &DiffHunk) -> String {
    let mut digest = Sha256::new();
    digest.update(hunk.header.as_bytes());
    for line in &hunk.lines {
        hash_line(&mut digest, line);
    }
    format!("{path}:{index}:{}.{}", digest_hex(digest), change_digest(hunk))
}

fn change_digest(hunk: &DiffHunk) -> String {
    let mut digest = Sha256::new();
    let mut anchor = hunk.old_start.saturating_sub(1);
    for line in &hunk.lines {
        if let Some(old_lineno) = line.old_lineno {
            anchor = old_lineno;
        }
        if line.origin != DiffLineOrigin::Context {
            digest.update(anchor.to_le_bytes());
            hash_line(&mut digest, line);
        }
    }
    digest_hex(digest)
}

fn hash_line(digest: &mut Sha256, line: &DiffLine) {
    let origin = match line.origin {
        DiffLineOrigin::Context => 0_u8,
        DiffLineOrigin::Addition => 1,
        DiffLineOrigin::Deletion => 2,
    };
    digest.update([origin]);
    digest.update((line.raw_content.len() as u64).to_le_bytes());
    digest.update(&line.raw_content);
}

fn digest_hex(digest: Sha256) -> String {
    let bytes = digest.finalize();
    bytes[..DIGEST_BYTES].iter().map(|byte| format!("{byte:02x}")).collect()
}
