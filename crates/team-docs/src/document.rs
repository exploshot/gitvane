use std::marker::PhantomData;

use loro::{
    ContainerID, ContainerType, ExportMode, ID, IdSpan, ImportStatus, JsonMapOp, JsonOpContent,
    LoroDoc, LoroError, LoroResult, LoroValue, VersionVector,
};
use shared_errors::{Error, Result, TeamDocumentRejection};
use shared_types::{MAX_TEAM_DOCUMENT_BYTES, OperationSpan};

use crate::{
    CodeNotes, MAX_PAYLOAD_BYTES, Multiplan, ReadMarks, ReviewState, ThreadDocument, Threads,
    WeeklyTotals, rejected,
};

pub const SCHEMA_VERSION: u32 = 1;

pub(crate) const SEPARATOR: char = '\u{1f}';
pub(crate) const META: &str = "meta";
const VERSION_MARK: char = '@';
const POSITION_DIGITS: usize = 20;
pub const NAME_SEPARATOR: char = '-';
const UNREGISTERED_DOCUMENT: &str = "document name is not registered to a schema";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TeamDocumentKind {
    Threads,
    ReadMarks,
    ReviewState,
    Multiplan,
    PullRequestThreads,
    WeeklyTotals,
    CodeNotes,
}

impl TeamDocumentKind {
    pub const ALL: [Self; 7] = [
        Self::Threads,
        Self::ReadMarks,
        Self::ReviewState,
        Self::Multiplan,
        Self::PullRequestThreads,
        Self::WeeklyTotals,
        Self::CodeNotes,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Threads => "threads",
            Self::ReadMarks => "read_marks",
            Self::ReviewState => "review_state",
            Self::Multiplan => "multiplan",
            Self::PullRequestThreads => "pull_request_threads",
            Self::WeeklyTotals => "weekly_totals",
            Self::CodeNotes => "code_notes",
        }
    }

    pub const fn document_prefix(self) -> &'static str {
        match self {
            Self::Threads => "branch-review-threads",
            Self::ReadMarks => "read-marks",
            Self::ReviewState => "branch-review-state",
            Self::Multiplan => "multiplan",
            Self::PullRequestThreads => "pr-threads",
            Self::WeeklyTotals => "weekly-totals",
            Self::CodeNotes => "code-notes",
        }
    }

    pub fn for_document(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| {
            name.strip_prefix(kind.document_prefix())
                .is_some_and(|rest| rest.starts_with(NAME_SEPARATOR))
        })
    }

    pub const fn rotates_as_review(self) -> bool {
        matches!(self, Self::Threads | Self::ReviewState)
    }

    fn new_document(self, name: &str, peer: u64) -> Result<Box<dyn ReplicaDocument>> {
        Ok(match self {
            Self::Threads => Box::new(TeamDocument::<Threads>::new(peer)?),
            Self::ReadMarks => Box::new(TeamDocument::<ReadMarks>::new(peer)?),
            Self::ReviewState => Box::new(TeamDocument::<ReviewState>::new(peer)?),
            Self::Multiplan => Box::new(TeamDocument::<Multiplan>::named(name, peer)?),
            Self::PullRequestThreads => Box::new(ThreadDocument::new(peer)?),
            Self::WeeklyTotals => Box::new(TeamDocument::<WeeklyTotals>::named(name, peer)?),
            Self::CodeNotes => Box::new(TeamDocument::<CodeNotes>::named(name, peer)?),
        })
    }

    fn empty_replica(self, name: &str, peer: u64) -> Result<Box<dyn ReplicaDocument>> {
        Ok(match self {
            Self::Threads => Box::new(TeamDocument::<Threads>::bare(None, peer)?),
            Self::ReadMarks => Box::new(TeamDocument::<ReadMarks>::bare(None, peer)?),
            Self::ReviewState => Box::new(TeamDocument::<ReviewState>::bare(None, peer)?),
            Self::Multiplan => Box::new(TeamDocument::<Multiplan>::bare(Some(name), peer)?),
            Self::PullRequestThreads => Box::new(ThreadDocument::new(peer)?),
            Self::WeeklyTotals => Box::new(TeamDocument::<WeeklyTotals>::bare(Some(name), peer)?),
            Self::CodeNotes => Box::new(TeamDocument::<CodeNotes>::bare(Some(name), peer)?),
        })
    }
}

pub trait ReplicaDocument {
    fn merge_all(&self, updates: &[&[u8]]) -> Result<()>;
    fn merge(&self, bytes: &[u8]) -> Result<()> {
        self.merge_all(&[bytes])
    }
    fn merge_stored(&self, bytes: &[u8]) -> Result<()> {
        self.merge(bytes)
    }
    fn snapshot(&self) -> Result<Vec<u8>>;
    fn updates_since(&self, logged: &[OperationSpan]) -> Result<Vec<Vec<u8>>>;
    fn held_operations(&self) -> HeldOperations;
    fn record_keys(&self) -> Vec<String>;
    fn record_count(&self) -> usize {
        self.record_keys().len()
    }
}

pub struct HeldOperations(VersionVector);

impl HeldOperations {
    pub fn of(logged: &[OperationSpan]) -> Self {
        Self(logged_version(logged))
    }

    pub(crate) fn in_document(doc: &LoroDoc) -> Self {
        Self(doc.oplog_vv())
    }

    pub fn include(&self, spans: &[OperationSpan]) -> bool {
        spans.iter().all(|span| self.0.get(&span.peer).is_some_and(|end| *end >= span.end))
    }
}

impl<S: Schema> ReplicaDocument for TeamDocument<S> {
    fn merge_all(&self, updates: &[&[u8]]) -> Result<()> {
        merge_verified(&self.doc, updates, |doc| self.verify(doc, S::verify_content))
    }

    fn merge_stored(&self, bytes: &[u8]) -> Result<()> {
        TeamDocument::merge_stored(self, bytes)
    }

    fn snapshot(&self) -> Result<Vec<u8>> {
        TeamDocument::snapshot(self)
    }

    fn updates_since(&self, logged: &[OperationSpan]) -> Result<Vec<Vec<u8>>> {
        export_since(&self.doc, logged)
    }

    fn held_operations(&self) -> HeldOperations {
        HeldOperations::in_document(&self.doc)
    }

    fn record_keys(&self) -> Vec<String> {
        S::CONTAINERS.iter().flat_map(|shape| self.keys(shape.name)).collect()
    }
}

fn registered_kind(name: &str) -> Result<TeamDocumentKind> {
    TeamDocumentKind::for_document(name)
        .ok_or_else(|| Error::Validation { reason: format!("{UNREGISTERED_DOCUMENT}: {name}") })
}

pub fn open_document(name: &str, peer: u64) -> Result<Box<dyn ReplicaDocument>> {
    registered_kind(name)?.new_document(name, peer)
}

pub fn open_replica(name: &str, peer: u64) -> Result<Box<dyn ReplicaDocument>> {
    registered_kind(name)?.empty_replica(name, peer)
}

pub struct ContainerShape {
    pub name: &'static str,
    pub parts: usize,
    pub position_last: bool,
    pub allowed_last: &'static [&'static str],
}

pub trait Schema {
    const KIND: TeamDocumentKind;
    const VERSION: u32 = SCHEMA_VERSION;
    const CONTAINERS: &'static [ContainerShape];
    const KEEPS_WRITTEN: bool = false;

    fn verify_content(_records: &Records) -> Result<()> {
        Ok(())
    }

    fn verify_stored_content(records: &Records) -> Result<()> {
        Self::verify_content(records)
    }
}

pub struct Records {
    document: Option<String>,
    operations: u64,
    containers: Vec<(&'static str, Vec<String>)>,
    written: Vec<String>,
}

impl Records {
    pub(crate) fn document(&self) -> Result<&str> {
        named_document(self.document.as_deref())
    }

    pub(crate) fn operations(&self) -> u64 {
        self.operations
    }

    pub(crate) fn written(&self) -> &[String] {
        &self.written
    }

    pub fn keys(&self, container: &str) -> &[String] {
        self.containers
            .iter()
            .find(|(name, _)| *name == container)
            .map_or(&[], |(_, keys)| keys.as_slice())
    }
}

fn named_document(name: Option<&str>) -> Result<&str> {
    name.ok_or_else(|| rejected(TeamDocumentRejection::DocumentMismatch))
}

pub struct TeamDocument<S: Schema> {
    name: Option<String>,
    doc: LoroDoc,
    schema: PhantomData<S>,
}

impl<S: Schema> TeamDocument<S> {
    pub fn new(peer: u64) -> Result<Self> {
        Self::begun(None, peer)
    }

    pub fn named(name: &str, peer: u64) -> Result<Self> {
        Self::begun(Some(name), peer)
    }

    pub fn replica(name: &str, peer: u64) -> Result<Self> {
        Self::bare(Some(name), peer)
    }

    fn begun(name: Option<&str>, peer: u64) -> Result<Self> {
        let document = Self::bare(name, peer)?;
        document.put(META, &version_mark::<S>(S::VERSION))?;
        document.commit();
        Ok(document)
    }

    pub fn from_snapshot(peer: u64, snapshot: &[u8]) -> Result<Self> {
        let document = Self::bare(None, peer)?;
        document.merge_stored(snapshot)?;
        Ok(document)
    }

    pub fn snapshot(&self) -> Result<Vec<u8>> {
        export_snapshot(&self.doc)
    }

    pub fn all_updates(&self) -> Result<Vec<u8>> {
        export_updates(&self.doc)
    }

    pub fn merge(&self, bytes: &[u8]) -> Result<()> {
        self.merge_all(&[bytes])
    }

    pub fn merge_stored(&self, bytes: &[u8]) -> Result<()> {
        merge_verified(&self.doc, &[bytes], |doc| self.verify(doc, S::verify_stored_content))
    }

    pub(crate) fn bare(name: Option<&str>, peer: u64) -> Result<Self> {
        Ok(Self { name: name.map(str::to_owned), doc: new_doc(peer)?, schema: PhantomData })
    }

    pub fn name(&self) -> Result<&str> {
        named_document(self.name.as_deref())
    }

    pub(crate) fn verify_stored(&self) -> Result<()> {
        self.verify(&self.doc, S::verify_stored_content)
    }

    pub(crate) fn last_editor(&self, container: &str, key: &str) -> Option<u64> {
        self.doc.get_map(container).get_last_editor(key)
    }

    pub(crate) fn last_lamport(&self, peer: u64) -> Result<u32> {
        let version = self.doc.oplog_vv();
        let end = version.get(&peer).ok_or_else(|| rejected(TeamDocumentRejection::Decode))?;
        lamport_at(&self.doc, peer, end - 1)
    }

    pub(crate) fn version(&self) -> VersionVector {
        self.doc.oplog_vv()
    }

    pub(crate) fn absorb(&self, parts: &[Vec<u8>]) -> Result<()> {
        imported(self.doc.import_batch(parts))
    }

    fn verify(&self, doc: &LoroDoc, verify_content: fn(&Records) -> Result<()>) -> Result<()> {
        Self::verify_schema(doc)?;
        let mut declared: Vec<&str> = S::CONTAINERS.iter().map(|shape| shape.name).collect();
        declared.push(META);
        verify_roots(doc, &declared, true)?;
        let mut containers = Vec::with_capacity(S::CONTAINERS.len());
        for shape in S::CONTAINERS {
            let keys = sorted_keys(doc, shape.name);
            for key in &keys {
                verify_record(shape, key)?;
            }
            containers.push((shape.name, keys));
        }
        let document = self.name.clone();
        let written = if S::KEEPS_WRITTEN { written_keys(doc, S::CONTAINERS)? } else { Vec::new() };
        verify_content(&Records { document, operations: operations(doc)?, containers, written })
    }

    fn verify_schema(doc: &LoroDoc) -> Result<()> {
        let prefix = format!("{}{VERSION_MARK}", S::KIND.as_str());
        let versions = sorted_keys(doc, META)
            .iter()
            .map(|mark| {
                mark.strip_prefix(&prefix)
                    .and_then(|version| version.parse::<u32>().ok())
                    .ok_or_else(|| rejected(TeamDocumentRejection::Decode))
            })
            .collect::<Result<Vec<u32>>>()?;
        match versions.into_iter().max() {
            Some(version) if version <= S::VERSION => Ok(()),
            Some(_) => Err(rejected(TeamDocumentRejection::UnsupportedSchema)),
            None => Err(rejected(TeamDocumentRejection::Decode)),
        }
    }

    pub(crate) fn put(&self, container: &str, key: &str) -> Result<()> {
        self.doc.get_map(container).insert(key, true).map_err(mutation_failed)?;
        Ok(())
    }

    pub(crate) fn remove(&self, container: &str, key: &str) -> Result<()> {
        self.doc.get_map(container).delete(key).map_err(mutation_failed)
    }

    pub(crate) fn commit(&self) {
        self.doc.commit();
    }

    pub(crate) fn keys(&self, container: &str) -> Vec<String> {
        sorted_keys(&self.doc, container)
    }
}

pub(crate) fn version_mark<S: Schema>(version: u32) -> String {
    format!("{}{VERSION_MARK}{version}", S::KIND.as_str())
}

pub(crate) fn mutation_failed<E>(_: E) -> Error {
    rejected(TeamDocumentRejection::Mutation)
}

pub(crate) fn new_doc(peer: u64) -> Result<LoroDoc> {
    let doc = LoroDoc::new();
    doc.set_peer_id(peer).map_err(mutation_failed)?;
    Ok(doc)
}

pub(crate) fn export_snapshot(doc: &LoroDoc) -> Result<Vec<u8>> {
    export_bounded(doc, ExportMode::snapshot())
}

pub(crate) fn export_updates(doc: &LoroDoc) -> Result<Vec<u8>> {
    export_bounded(doc, ExportMode::all_updates())
}

fn export_bounded(doc: &LoroDoc, mode: ExportMode<'_>) -> Result<Vec<u8>> {
    let bytes = doc.export(mode).map_err(|_| rejected(TeamDocumentRejection::Encode))?;
    if bytes.len() > MAX_TEAM_DOCUMENT_BYTES {
        return Err(rejected(TeamDocumentRejection::TooLarge));
    }
    Ok(bytes)
}

fn operations(doc: &LoroDoc) -> Result<u64> {
    doc.oplog_vv().iter().try_fold(0, |total: u64, (_, end)| {
        u64::try_from(*end)
            .ok()
            .and_then(|end| total.checked_add(end))
            .ok_or_else(|| rejected(TeamDocumentRejection::Decode))
    })
}

fn written_keys(doc: &LoroDoc, shapes: &[ContainerShape]) -> Result<Vec<String>> {
    if doc.is_shallow() {
        return Err(rejected(TeamDocumentRejection::Decode));
    }
    let history = doc
        .export_json_updates(&VersionVector::default(), &doc.oplog_vv())
        .map_err(|_| rejected(TeamDocumentRejection::Decode))?;
    let declared: Vec<ContainerID> =
        shapes.iter().map(|shape| ContainerID::new_root(shape.name, ContainerType::Map)).collect();
    Ok(history
        .changes
        .into_iter()
        .flat_map(|change| change.ops)
        .filter(|operation| declared.contains(&operation.container))
        .filter_map(|operation| match operation.content {
            JsonOpContent::Map(JsonMapOp::Insert { key, .. }) => Some(key),
            _ => None,
        })
        .collect())
}

pub(crate) fn sorted_keys(doc: &LoroDoc, container: &str) -> Vec<String> {
    let mut keys = Vec::new();
    doc.get_map(container).for_each(|key, _| keys.push(key.to_owned()));
    keys.sort();
    keys
}

pub(crate) fn import_into(doc: &LoroDoc, bytes: &[u8]) -> Result<()> {
    imported(doc.import(bytes))
}

fn imported(status: LoroResult<ImportStatus>) -> Result<()> {
    let status = status.map_err(|error| match error {
        LoroError::ImportUpdatesThatDependsOnOutdatedVersion => {
            rejected(TeamDocumentRejection::OutdatedUpdate)
        }
        LoroError::UsedOpID { .. } => rejected(TeamDocumentRejection::ReusedOperationId),
        _ => rejected(TeamDocumentRejection::Decode),
    })?;
    if status.pending.is_some_and(|pending| !pending.is_empty()) {
        return Err(rejected(TeamDocumentRejection::OutdatedUpdate));
    }
    Ok(())
}

pub(crate) fn merge_verified(
    live: &LoroDoc,
    updates: &[&[u8]],
    verify: impl FnOnce(&LoroDoc) -> Result<()>,
) -> Result<()> {
    if updates.iter().any(|bytes| bytes.len() > MAX_TEAM_DOCUMENT_BYTES) {
        return Err(rejected(TeamDocumentRejection::TooLarge));
    }
    let scratch = LoroDoc::new();
    import_into(&scratch, &export_snapshot(live)?)?;
    for bytes in updates {
        import_into(&scratch, bytes)?;
    }
    verify(&scratch)?;
    export_snapshot(&scratch)?;
    updates.iter().try_for_each(|bytes| import_into(live, bytes))
}

fn logged_version(logged: &[OperationSpan]) -> VersionVector {
    let mut spans = logged.to_vec();
    spans.sort_by_key(|span| (span.peer, span.start));
    let mut version = VersionVector::new();
    for span in spans {
        let reached = version.get(&span.peer).map_or(0, |counter| *counter);
        if span.start <= reached && reached < span.end {
            version.set_end(ID::new(span.peer, span.end));
        }
    }
    version
}

pub(crate) fn export_since(doc: &LoroDoc, logged: &[OperationSpan]) -> Result<Vec<Vec<u8>>> {
    let missing = logged_version(logged).get_missing_span(&doc.oplog_vv());
    if missing.is_empty() {
        return Ok(Vec::new());
    }
    let mut parts = Vec::new();
    export_parts(doc, &missing, &mut parts)?;
    Ok(parts)
}

fn export_parts(doc: &LoroDoc, spans: &[IdSpan], parts: &mut Vec<Vec<u8>>) -> Result<()> {
    let bytes = doc
        .export(ExportMode::updates_in_range(spans))
        .map_err(|_| rejected(TeamDocumentRejection::Encode))?;
    if bytes.len() <= MAX_PAYLOAD_BYTES {
        parts.push(bytes);
        return Ok(());
    }
    let (first, second) =
        halves(doc, spans)?.ok_or_else(|| rejected(TeamDocumentRejection::TooLarge))?;
    export_parts(doc, &first, parts)?;
    export_parts(doc, &second, parts)
}

type Halves = (Vec<IdSpan>, Vec<IdSpan>);

fn halves(doc: &LoroDoc, spans: &[IdSpan]) -> Result<Option<Halves>> {
    let (mut low, mut high) = (u32::MAX, 0);
    for span in spans {
        low = low.min(lamport_at(doc, span.peer, span.counter.start)?);
        high = high.max(lamport_at(doc, span.peer, span.counter.end - 1)?);
    }
    if low >= high {
        let (first, second) = spans.split_at(spans.len() / 2);
        return Ok((!first.is_empty()).then(|| (first.to_vec(), second.to_vec())));
    }
    let middle = low + (high - low) / 2;
    let (mut first, mut second) = (Vec::new(), Vec::new());
    for span in spans {
        let (mut cut, mut end) = (span.counter.start, span.counter.end);
        while cut < end {
            let at = cut + (end - cut) / 2;
            if lamport_at(doc, span.peer, at)? <= middle {
                cut = at + 1;
            } else {
                end = at;
            }
        }
        if span.counter.start < cut {
            first.push(IdSpan::new(span.peer, span.counter.start, cut));
        }
        if cut < span.counter.end {
            second.push(IdSpan::new(span.peer, cut, span.counter.end));
        }
    }
    Ok(Some((first, second)))
}

fn lamport_at(doc: &LoroDoc, peer: u64, counter: i32) -> Result<u32> {
    doc.get_change(ID::new(peer, counter))
        .and_then(|change| change.lamport.checked_add_signed(counter - change.id.counter))
        .ok_or_else(|| rejected(TeamDocumentRejection::Encode))
}

pub(crate) fn verify_roots(doc: &LoroDoc, declared: &[&str], boolean_values: bool) -> Result<()> {
    let LoroValue::Map(roots) = doc.get_deep_value() else {
        return Err(rejected(TeamDocumentRejection::MalformedRecord));
    };
    for (name, container) in roots.iter() {
        if !declared.contains(&name.as_str()) {
            return Err(rejected(TeamDocumentRejection::UndeclaredContainer));
        }
        let LoroValue::Map(records) = container else {
            return Err(rejected(TeamDocumentRejection::MalformedRecord));
        };
        if boolean_values && records.values().any(|value| !matches!(value, LoroValue::Bool(true))) {
            return Err(rejected(TeamDocumentRejection::MalformedRecord));
        }
    }
    Ok(())
}

fn verify_record(shape: &ContainerShape, key: &str) -> Result<()> {
    let parts: Vec<&str> = key.splitn(shape.parts, SEPARATOR).collect();
    let malformed = parts.len() != shape.parts || parts.iter().any(|part| part.is_empty());
    let Some(last) = parts.last().copied() else {
        return Err(rejected(TeamDocumentRejection::MalformedRecord));
    };
    let bad_position = shape.position_last
        && (last.len() != POSITION_DIGITS
            || !last.bytes().all(|byte| byte.is_ascii_digit())
            || last.parse::<u64>().is_err());
    let bad_value = !shape.allowed_last.is_empty() && !shape.allowed_last.contains(&last);
    if malformed || bad_position || bad_value {
        return Err(rejected(TeamDocumentRejection::MalformedRecord));
    }
    Ok(())
}

pub(crate) fn require_identifier(identifier: &str) -> Result<()> {
    if identifier.is_empty() || identifier.contains(SEPARATOR) {
        return Err(rejected(TeamDocumentRejection::invalid_identifier(identifier)));
    }
    Ok(())
}

pub(crate) fn require_text(text: &str) -> Result<()> {
    if text.is_empty() {
        return Err(rejected(TeamDocumentRejection::invalid_identifier(text)));
    }
    Ok(())
}

pub(crate) fn join(parts: &[&str]) -> String {
    parts.join(&SEPARATOR.to_string())
}

pub(crate) fn split<const N: usize>(key: &str) -> Result<[&str; N]> {
    let parts: Vec<&str> = key.splitn(N, SEPARATOR).collect();
    parts.try_into().map_err(|_| rejected(TeamDocumentRejection::MalformedRecord))
}

pub(crate) fn position_text(position: u64) -> String {
    format!("{:0width$}", position, width = POSITION_DIGITS)
}

pub(crate) fn parse_position(text: &str) -> Result<u64> {
    text.parse().map_err(|_| rejected(TeamDocumentRejection::MalformedRecord))
}
