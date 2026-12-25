use std::path::PathBuf;

use git2::{ErrorCode, Repository};
use shared_errors::Error;

const OPERATION: &str = "sparse_patterns";
const SPARSE_CHECKOUT_CONFIG: &str = "core.sparseCheckout";
const SPARSE_CHECKOUT_FILE: &str = "info/sparse-checkout";
const MAX_SPARSE_FILE_BYTES: u64 = 10 * 1024 * 1024;
const SPARSE_FILE_TOO_LARGE: &str = "sparse-checkout pattern file is too large";
const SPARSE_FILE_UNREADABLE: &str = "sparse-checkout pattern file is unreadable";

#[derive(Debug)]
pub(crate) struct SparsePatterns {
    enabled: bool,
    patterns: Vec<Pattern>,
}

#[derive(Debug)]
struct Pattern {
    negated: bool,
    directory_only: bool,
    anchored: bool,
    segments: Vec<Vec<u8>>,
}

impl SparsePatterns {
    pub(crate) fn load(repo: &Repository) -> Result<Self, Error> {
        let enabled = match repo
            .config()
            .map_err(|error| crate::repository::git_err(OPERATION, error))?
            .get_bool(SPARSE_CHECKOUT_CONFIG)
        {
            Ok(value) => value,
            Err(error) if error.code() == ErrorCode::NotFound => false,
            Err(error) => return Err(crate::repository::git_err(OPERATION, error)),
        };
        if !enabled {
            return Ok(Self { enabled: false, patterns: Vec::new() });
        }
        let path = sparse_checkout_path(repo);
        let patterns = match read_bounded(&path)? {
            Some(contents) => contents.lines().filter_map(parse_line).collect(),
            None => return Ok(Self { enabled: false, patterns: Vec::new() }),
        };
        Ok(Self { enabled: true, patterns })
    }

    pub(crate) fn enabled(&self) -> bool {
        self.enabled
    }

    pub(crate) fn included(&self, path: &[u8], is_directory: bool) -> bool {
        if !self.enabled {
            return true;
        }
        let segments = split_segments(path);
        let mut included = false;
        for pattern in &self.patterns {
            let self_match =
                (!pattern.directory_only || is_directory) && pattern_matches(pattern, &segments);
            let ancestor_match = pattern.directory_only && ancestor_matches(pattern, &segments);
            if self_match || ancestor_match {
                included = !pattern.negated;
            }
        }
        included
    }
}

fn sparse_checkout_path(repo: &Repository) -> PathBuf {
    repo.path().join(SPARSE_CHECKOUT_FILE)
}

fn read_bounded(path: &std::path::Path) -> Result<Option<String>, Error> {
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(Error::Validation { reason: SPARSE_FILE_UNREADABLE.to_owned() }),
    };
    if !metadata.is_file() {
        return Err(Error::Validation { reason: SPARSE_FILE_UNREADABLE.to_owned() });
    }
    if metadata.len() > MAX_SPARSE_FILE_BYTES {
        return Err(Error::Validation { reason: SPARSE_FILE_TOO_LARGE.to_owned() });
    }
    let contents = std::fs::read_to_string(path)
        .map_err(|_| Error::Validation { reason: SPARSE_FILE_UNREADABLE.to_owned() })?;
    Ok(Some(contents))
}

fn parse_line(line: &str) -> Option<Pattern> {
    let line = line.trim_end_matches(['\r', '\n']);
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let mut rest = line;
    let negated = if let Some(stripped) = rest.strip_prefix('!') {
        rest = stripped;
        true
    } else {
        false
    };
    if rest.is_empty() {
        return None;
    }
    let directory_only = rest.ends_with('/') && rest.len() > 1;
    let body = if directory_only { &rest[..rest.len() - 1] } else { rest };
    let anchored = body.contains('/');
    let body = match body.strip_prefix('/') {
        Some(stripped) => stripped,
        None => body,
    };
    let segments = body.split('/').map(|segment| segment.as_bytes().to_vec()).collect();
    Some(Pattern { negated, directory_only, anchored, segments })
}

fn split_segments(path: &[u8]) -> Vec<&[u8]> {
    path.split(|&byte| byte == b'/').filter(|segment| !segment.is_empty()).collect()
}

fn pattern_matches(pattern: &Pattern, path_segments: &[&[u8]]) -> bool {
    if pattern.anchored {
        let segments: Vec<&[u8]> = pattern.segments.iter().map(Vec::as_slice).collect();
        segments_match(&segments, path_segments)
    } else {
        let mut prefixed: Vec<&[u8]> = vec![DOUBLE_STAR];
        prefixed.extend(pattern.segments.iter().map(Vec::as_slice));
        segments_match(&prefixed, path_segments)
    }
}

fn ancestor_matches(pattern: &Pattern, path_segments: &[&[u8]]) -> bool {
    for depth in 1..path_segments.len() {
        if pattern_matches(pattern, &path_segments[..depth]) {
            return true;
        }
    }
    false
}

const DOUBLE_STAR: &[u8] = b"**";

fn segments_match(pattern_segments: &[&[u8]], text_segments: &[&[u8]]) -> bool {
    match pattern_segments.split_first() {
        None => text_segments.is_empty(),
        Some((segment, rest)) if *segment == DOUBLE_STAR => {
            if segments_match(rest, text_segments) {
                return true;
            }
            match text_segments.split_first() {
                Some((_, tail)) => segments_match(pattern_segments, tail),
                None => false,
            }
        }
        Some((segment, rest)) => match text_segments.split_first() {
            Some((candidate, tail)) => {
                segment_matches(segment, candidate) && segments_match(rest, tail)
            }
            None => false,
        },
    }
}

fn segment_matches(pattern: &[u8], text: &[u8]) -> bool {
    fn step(pattern: &[u8], text: &[u8]) -> bool {
        match (pattern.first(), text.first()) {
            (None, None) => true,
            (Some(b'*'), _) => {
                step(&pattern[1..], text) || (!text.is_empty() && step(pattern, &text[1..]))
            }
            (Some(b'?'), Some(_)) => step(&pattern[1..], &text[1..]),
            (Some(expected), Some(found)) if expected == found => step(&pattern[1..], &text[1..]),
            _ => false,
        }
    }
    step(pattern, text)
}
