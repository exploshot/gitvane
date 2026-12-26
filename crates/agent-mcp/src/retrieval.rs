use crate::broker::{ReadCheckpoint, ToolReadSource};
use shared_errors::{AgentToolingRejection, Error, Result};
use shared_types::agent_tooling::{
    BlobOid, BlobReadRequest, CodeGrepRequest, CodeSearchRequest, CodeTreeEntry, CodeTreeRequest,
    LineRange, MAX_RETRIEVAL_TEXT_BYTES, MAX_TOOL_PAYLOAD_BYTES, RetrievalExcerpt, RetrievalPath,
    RetrievalRepository, RetrievalSource, RetrievalTrust, RetrievedText, RunToolGrant,
    ToolIdentifier, ToolResult,
};
use std::collections::HashMap;
use std::time::Duration;
use workspace_runtime::code_index::{CodeSearchReport, DEFAULT_CODE_SEARCH_LIMIT};
use workspace_runtime::code_notes::AuthoredCodeNote;
use workspace_runtime::reads::ReadOperation;
use workspace_runtime::tool_patch::{is_secret_path, without_secrets};

pub const RETRIEVAL_REVISION: &str = "HEAD";
pub const MAX_RETRIEVAL_RESULT_BYTES: usize = 32 * 1024;
pub const MAX_RETRIEVAL_ENTRIES: usize = 256;
const AGENT_NOTE_PREFIX: &str = "[Written by an agent:";
const OLDER_VERSION_NOTE: &str = "(written for an older version) ";
const MAX_NOTED_RESULT_BYTES: usize = MAX_TOOL_PAYLOAD_BYTES - ENTRY_OVERHEAD_BYTES;
const ENTRY_OVERHEAD_BYTES: usize = 512;
const INDEX_WAIT: Duration = Duration::from_secs(12);
const BLOB_KIND: &str = "blob";
const LINE_TERMINATOR: char = '\n';

fn rejected(reason: AgentToolingRejection) -> Error {
    Error::AgentTooling { reason }
}

fn range_rejected() -> Error {
    rejected(AgentToolingRejection::RangeRejected)
}

fn line_number(value: usize) -> Result<u32> {
    u32::try_from(value).map_err(|_| range_rejected())
}

struct Budget {
    used: usize,
    entries: usize,
}

impl Budget {
    fn new() -> Self {
        Self { used: 0, entries: 0 }
    }

    fn admits(&mut self, bytes: usize) -> bool {
        let cost = bytes.saturating_add(ENTRY_OVERHEAD_BYTES);
        if self.entries == MAX_RETRIEVAL_ENTRIES
            || self.used.saturating_add(cost) > MAX_RETRIEVAL_RESULT_BYTES
        {
            return false;
        }
        self.used += cost;
        self.entries += 1;
        true
    }
}

async fn reviews_automatically<S: ToolReadSource>(
    source: &S,
    grant: &RunToolGrant,
) -> Result<bool> {
    Ok(source.review_range(grant).await?.is_some_and(|range| range.automatic))
}

async fn list_blobs<S: ToolReadSource>(
    source: &S,
    grant: &RunToolGrant,
    path: Option<String>,
    recursive: bool,
    checkpoint: ReadCheckpoint,
) -> Result<Vec<git_engine::TreeEntry>> {
    let entries = source
        .read(
            grant,
            ReadOperation::ListTree { revision: RETRIEVAL_REVISION.to_owned(), path, recursive },
            checkpoint,
        )
        .await?
        .into_list_tree()?;
    Ok(entries.into_iter().filter(|entry| entry.kind == BLOB_KIND).collect())
}

pub(crate) async fn code_grep<S: ToolReadSource>(
    source: &S,
    grant: &RunToolGrant,
    request: &CodeGrepRequest,
    checkpoint: ReadCheckpoint,
) -> Result<ToolResult> {
    let pathspecs = request.path.iter().map(|path| path.as_str().to_owned()).collect();
    let report = source
        .read(
            grant,
            ReadOperation::GrepTree {
                pattern: request.pattern.as_str().to_owned(),
                revision: Some(RETRIEVAL_REVISION.to_owned()),
                pathspecs,
            },
            checkpoint.clone(),
        )
        .await?
        .into_grep_tree()?;
    let oids: HashMap<String, String> = list_blobs(source, grant, None, true, checkpoint)
        .await?
        .into_iter()
        .map(|entry| (entry.path, entry.oid))
        .collect();
    let repository = RetrievalRepository::new(source.repository_identity(grant).await?)?;
    let mut budget = Budget::new();
    let mut excerpts = Vec::new();
    let mut truncated = report.truncated || report.lines_truncated;
    let automatic = reviews_automatically(source, grant).await?;
    for mut found in report.matches {
        if automatic {
            if is_secret_path(&found.path) {
                truncated = true;
                continue;
            }
            found.text = without_secrets(&found.text, true);
        }
        let Some(oid) = oids.get(&found.path) else {
            return Err(rejected(AgentToolingRejection::RejectedResult));
        };
        if !budget.admits(found.path.len() + found.text.len()) {
            truncated = true;
            break;
        }
        let line = line_number(found.line)?;
        excerpts.push(RetrievalExcerpt {
            repository: repository.clone(),
            blob_oid: BlobOid::new(oid.clone())?,
            path: RetrievalPath::new(found.path)?,
            line_range: LineRange::new(line, line)?,
            source: RetrievalSource::LocalObject,
            trust: RetrievalTrust::Untrusted,
            text: RetrievedText::new(found.text)?,
            truncated: false,
        });
    }
    Ok(ToolResult::CodeGrep { excerpts, truncated })
}

async fn search<S: ToolReadSource>(
    source: &S,
    grant: &RunToolGrant,
    request: &CodeSearchRequest,
    checkpoint: ReadCheckpoint,
) -> Result<CodeSearchReport> {
    source
        .read(
            grant,
            ReadOperation::CodeSearch {
                query: request.query.as_str().to_owned(),
                limit: DEFAULT_CODE_SEARCH_LIMIT,
            },
            checkpoint,
        )
        .await?
        .into_code_search()
}

pub(crate) async fn code_search<S: ToolReadSource>(
    source: &S,
    grant: &RunToolGrant,
    request: &CodeSearchRequest,
    checkpoint: ReadCheckpoint,
) -> Result<ToolResult> {
    let mut report = search(source, grant, request, checkpoint.clone()).await?;
    if !report.complete {
        let build = source.read(grant, ReadOperation::CodeIndexBuild {}, checkpoint.clone());
        let built = tokio::time::timeout(INDEX_WAIT, build).await.ok().transpose()?;
        if built.is_some() {
            report = search(source, grant, request, checkpoint).await?;
        }
    }
    let repository = RetrievalRepository::new(source.repository_identity(grant).await?)?;
    let mut budget = Budget::new();
    let mut excerpts = Vec::new();
    let mut truncated = report.truncated;
    for hit in report.hits {
        let encoded = serde_json::to_vec(&hit.text)
            .map_err(|_| rejected(AgentToolingRejection::RejectedResult))?;
        if !budget.admits(hit.path.len() + encoded.len()) {
            truncated = true;
            break;
        }
        excerpts.push(RetrievalExcerpt {
            repository: repository.clone(),
            blob_oid: BlobOid::new(hit.blob_oid)?,
            path: RetrievalPath::new(hit.path)?,
            line_range: LineRange::new(hit.first_line, hit.last_line)?,
            source: RetrievalSource::LocalObject,
            trust: RetrievalTrust::Untrusted,
            text: RetrievedText::new(hit.text)?,
            truncated: hit.text_truncated,
        });
    }
    Ok(ToolResult::CodeSearch { excerpts, truncated, complete: report.complete })
}

pub(crate) async fn code_tree<S: ToolReadSource>(
    source: &S,
    grant: &RunToolGrant,
    request: &CodeTreeRequest,
    checkpoint: ReadCheckpoint,
) -> Result<ToolResult> {
    let path = request.path.as_ref().map(|path| path.as_str().to_owned());
    let listed = list_blobs(source, grant, path, true, checkpoint).await?;
    let mut budget = Budget::new();
    let mut entries = Vec::new();
    let mut truncated = false;
    for entry in listed {
        if !budget.admits(entry.path.len() + entry.oid.len()) {
            truncated = true;
            break;
        }
        entries.push(CodeTreeEntry {
            path: RetrievalPath::new(entry.path)?,
            blob_oid: BlobOid::new(entry.oid)?,
        });
    }
    Ok(ToolResult::CodeTree { entries, truncated })
}

fn bounded_prefix(text: &str, limit: usize) -> &str {
    let mut end = limit.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

struct Slice {
    text: String,
    first: u32,
    last: u32,
    truncated: bool,
}

fn slice_lines(content: &str, range: Option<LineRange>) -> Result<Slice> {
    if content.is_empty() {
        return Ok(Slice { text: String::new(), first: 1, last: 1, truncated: false });
    }
    let lines: Vec<&str> = content.split_inclusive(LINE_TERMINATOR).collect();
    let total = line_number(lines.len())?;
    let (first, last) = match range {
        Some(range) => (range.start(), range.end().min(total)),
        None => (1, total),
    };
    if first == 0 || first > last {
        return Err(range_rejected());
    }
    let from = usize::try_from(first - 1).map_err(|_| range_rejected())?;
    let to = usize::try_from(last).map_err(|_| range_rejected())?;
    let mut text = String::new();
    let mut included = 0u32;
    let mut truncated = false;
    for line in &lines[from..to] {
        if text.len() + line.len() > MAX_RETRIEVAL_TEXT_BYTES {
            truncated = true;
            if included == 0 {
                text.push_str(bounded_prefix(line, MAX_RETRIEVAL_TEXT_BYTES));
                included = 1;
            }
            break;
        }
        text.push_str(line);
        included += 1;
    }
    Ok(Slice { text, first, last: first + included - 1, truncated })
}

pub(crate) async fn blob_read<S: ToolReadSource>(
    source: &S,
    grant: &RunToolGrant,
    request: &BlobReadRequest,
    checkpoint: ReadCheckpoint,
) -> Result<ToolResult> {
    let automatic = reviews_automatically(source, grant).await?;
    if automatic && is_secret_path(request.path.as_str()) {
        return Err(rejected(AgentToolingRejection::PathRejected));
    }
    let listed = list_blobs(
        source,
        grant,
        Some(request.path.as_str().to_owned()),
        false,
        checkpoint.clone(),
    )
    .await?;
    let named = listed
        .iter()
        .any(|entry| entry.path == request.path.as_str() && entry.oid == request.blob_oid.as_str());
    if !named {
        return Err(rejected(AgentToolingRejection::PathRejected));
    }
    let mut object = source
        .read(
            grant,
            ReadOperation::ReadObject {
                object: request.blob_oid.as_str().to_owned(),
                content: true,
            },
            checkpoint,
        )
        .await?
        .into_read_object()?;
    if object.kind != BLOB_KIND {
        return Err(rejected(AgentToolingRejection::OidRejected));
    }
    if automatic {
        object.pretty = without_secrets(&object.pretty, false);
    }
    let slice = slice_lines(&object.pretty, request.line_range)?;
    let excerpt = RetrievalExcerpt {
        repository: RetrievalRepository::new(source.repository_identity(grant).await?)?,
        blob_oid: request.blob_oid.clone(),
        path: request.path.clone(),
        line_range: LineRange::new(slice.first, slice.last)?,
        source: RetrievalSource::LocalObject,
        trust: RetrievalTrust::Untrusted,
        text: RetrievedText::new(slice.text)?,
        truncated: slice.truncated,
    };
    let mut notes_incomplete = false;
    let mut notes_unavailable = false;
    let mut notes = Vec::new();
    let mut used = encoded_bytes(&excerpt)?;
    match source.code_notes(grant, request.path.as_str()).await {
        Ok(Some(held)) => {
            for held in held {
                let Ok(note) = note_excerpt(&excerpt, held, automatic) else {
                    notes_unavailable = true;
                    continue;
                };
                used = used.saturating_add(encoded_bytes(&note)?);
                if used > MAX_NOTED_RESULT_BYTES {
                    notes_incomplete = true;
                    break;
                }
                notes.push(note);
            }
        }
        Ok(None) | Err(_) => notes_unavailable = true,
    }
    Ok(ToolResult::BlobRead { excerpt, notes, notes_incomplete, notes_unavailable })
}

fn encoded_bytes(excerpt: &RetrievalExcerpt) -> Result<usize> {
    serde_json::to_vec(excerpt)
        .map(|encoded| encoded.len())
        .map_err(|_| rejected(AgentToolingRejection::RejectedResult))
}

fn note_excerpt(
    blob: &RetrievalExcerpt,
    held: AuthoredCodeNote,
    automatic: bool,
) -> Result<RetrievalExcerpt> {
    let anchor = held.note.anchor.anchor;
    let current = anchor.head_oid == blob.blob_oid.as_str();
    let line_range = match anchor.line_start {
        start if current && start > 0 => LineRange::new(start, anchor.line_end)?,
        _ => blob.line_range,
    };
    let mut text = if automatic { without_secrets(&held.note.text, true) } else { held.note.text };
    if !current {
        text.insert_str(0, OLDER_VERSION_NOTE);
    }
    if let Some(agent) = &held.note.agent {
        text.insert_str(0, &format!("{AGENT_NOTE_PREFIX} {agent}]\n"));
    }
    Ok(RetrievalExcerpt {
        repository: blob.repository.clone(),
        blob_oid: blob.blob_oid.clone(),
        path: blob.path.clone(),
        line_range,
        source: RetrievalSource::PeerAnnotation { device_id: ToolIdentifier::new(held.device_id)? },
        trust: RetrievalTrust::Untrusted,
        text: RetrievedText::new(text)?,
        truncated: false,
    })
}
