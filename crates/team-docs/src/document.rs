use std::marker::PhantomData;

use loro::{ExportMode, LoroDoc, LoroError};
use shared_errors::{Error, Result, TeamDocumentRejection};

use crate::{Multiplan, ReadMarks, ReviewState, ThreadDocument, Threads, rejected};

pub const SCHEMA_VERSION: u32 = 1;

pub(crate) const SEPARATOR: char = '\u{1f}';
const META: &str = "meta";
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
}

impl TeamDocumentKind {
    pub const ALL: [Self; 5] = [
        Self::Threads,
        Self::ReadMarks,
        Self::ReviewState,
        Self::Multiplan,
        Self::PullRequestThreads,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Threads => "threads",
            Self::ReadMarks => "read_marks",
            Self::ReviewState => "review_state",
            Self::Multiplan => "multiplan",
            Self::PullRequestThreads => "pull_request_threads",
        }
    }

    pub const fn document_prefix(self) -> &'static str {
        match self {
            Self::Threads => "branch-review-threads",
            Self::ReadMarks => "read-marks",
            Self::ReviewState => "branch-review-state",
            Self::Multiplan => "multiplan",
            Self::PullRequestThreads => "pr-threads",
        }
    }

    pub fn for_document(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| {
            name.strip_prefix(kind.document_prefix())
                .is_some_and(|rest| rest.starts_with(NAME_SEPARATOR))
        })
    }

    fn new_document(self, peer: u64) -> Result<Box<dyn ReplicaDocument>> {
        Ok(match self {
            Self::Threads => Box::new(TeamDocument::<Threads>::new(peer)?),
            Self::ReadMarks => Box::new(TeamDocument::<ReadMarks>::new(peer)?),
            Self::ReviewState => Box::new(TeamDocument::<ReviewState>::new(peer)?),
            Self::Multiplan => Box::new(TeamDocument::<Multiplan>::new(peer)?),
            Self::PullRequestThreads => Box::new(ThreadDocument::new(peer)?),
        })
    }
}

pub trait ReplicaDocument {
    fn merge(&self, bytes: &[u8]) -> Result<()>;
    fn snapshot(&self) -> Result<Vec<u8>>;
    fn record_count(&self) -> usize;
}

impl<S: Schema> ReplicaDocument for TeamDocument<S> {
    fn merge(&self, bytes: &[u8]) -> Result<()> {
        TeamDocument::merge(self, bytes)
    }

    fn snapshot(&self) -> Result<Vec<u8>> {
        TeamDocument::snapshot(self)
    }

    fn record_count(&self) -> usize {
        S::CONTAINERS.iter().map(|shape| self.keys(shape.name).len()).sum()
    }
}

pub fn open_document(name: &str, peer: u64) -> Result<Box<dyn ReplicaDocument>> {
    TeamDocumentKind::for_document(name)
        .ok_or_else(|| Error::Validation { reason: format!("{UNREGISTERED_DOCUMENT}: {name}") })?
        .new_document(peer)
}

pub const MAX_DOCUMENT_BYTES: usize = 8 * 1024 * 1024;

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
}

pub struct TeamDocument<S: Schema> {
    doc: LoroDoc,
    schema: PhantomData<S>,
}

impl<S: Schema> TeamDocument<S> {
    pub fn new(peer: u64) -> Result<Self> {
        let document = Self::bare(peer)?;
        document.put(META, &format!("{}{VERSION_MARK}{}", S::KIND.as_str(), S::VERSION))?;
        document.commit();
        Ok(document)
    }

    pub fn from_snapshot(peer: u64, snapshot: &[u8]) -> Result<Self> {
        let document = Self::bare(peer)?;
        document.import(snapshot)?;
        Ok(document)
    }

    pub fn snapshot(&self) -> Result<Vec<u8>> {
        export_snapshot(&self.doc)
    }

    pub fn all_updates(&self) -> Result<Vec<u8>> {
        export_updates(&self.doc)
    }

    pub fn merge(&self, bytes: &[u8]) -> Result<()> {
        self.import(bytes)
    }

    fn bare(peer: u64) -> Result<Self> {
        Ok(Self { doc: new_doc(peer)?, schema: PhantomData })
    }

    fn import(&self, bytes: &[u8]) -> Result<()> {
        if bytes.len() > MAX_DOCUMENT_BYTES {
            return Err(rejected(TeamDocumentRejection::TooLarge));
        }
        let scratch = LoroDoc::new();
        import_into(&scratch, &self.snapshot()?)?;
        import_into(&scratch, bytes)?;
        Self::verify(&scratch)?;
        import_into(&self.doc, bytes)
    }

    fn verify(doc: &LoroDoc) -> Result<()> {
        Self::verify_schema(doc)?;
        for shape in S::CONTAINERS {
            for key in sorted_keys(doc, shape.name) {
                verify_record(shape, &key)?;
            }
        }
        Ok(())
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

pub(crate) fn mutation_failed<E>(_: E) -> Error {
    rejected(TeamDocumentRejection::Mutation)
}

pub(crate) fn new_doc(peer: u64) -> Result<LoroDoc> {
    let doc = LoroDoc::new();
    doc.set_peer_id(peer).map_err(mutation_failed)?;
    Ok(doc)
}

pub(crate) fn export_snapshot(doc: &LoroDoc) -> Result<Vec<u8>> {
    doc.export(ExportMode::snapshot()).map_err(|_| rejected(TeamDocumentRejection::Encode))
}

pub(crate) fn export_updates(doc: &LoroDoc) -> Result<Vec<u8>> {
    doc.export(ExportMode::all_updates()).map_err(|_| rejected(TeamDocumentRejection::Encode))
}

pub(crate) fn sorted_keys(doc: &LoroDoc, container: &str) -> Vec<String> {
    let mut keys = Vec::new();
    doc.get_map(container).for_each(|key, _| keys.push(key.to_owned()));
    keys.sort();
    keys
}

pub(crate) fn import_into(doc: &LoroDoc, bytes: &[u8]) -> Result<()> {
    doc.import(bytes).map_err(|error| match error {
        LoroError::ImportUpdatesThatDependsOnOutdatedVersion => {
            rejected(TeamDocumentRejection::OutdatedUpdate)
        }
        _ => rejected(TeamDocumentRejection::Decode),
    })?;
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
        return Err(rejected(TeamDocumentRejection::InvalidIdentifier));
    }
    Ok(())
}

pub(crate) fn require_text(text: &str) -> Result<()> {
    if text.is_empty() {
        return Err(rejected(TeamDocumentRejection::InvalidIdentifier));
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
