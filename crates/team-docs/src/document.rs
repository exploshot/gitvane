use std::marker::PhantomData;

use loro::{ExportMode, LoroDoc, LoroError};
use shared_errors::{Result, TeamDocumentRejection};

use crate::rejected;

pub const SCHEMA_VERSION: u32 = 1;

pub(crate) const SEPARATOR: char = '\u{1f}';
const META: &str = "meta";
const VERSION_MARK: char = '@';
const POSITION_DIGITS: usize = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TeamDocumentKind {
    Threads,
    ReadMarks,
    ReviewState,
    Multiplan,
}

impl TeamDocumentKind {
    pub const ALL: [Self; 4] = [Self::Threads, Self::ReadMarks, Self::ReviewState, Self::Multiplan];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Threads => "threads",
            Self::ReadMarks => "read_marks",
            Self::ReviewState => "review_state",
            Self::Multiplan => "multiplan",
        }
    }
}

pub trait Schema {
    const KIND: TeamDocumentKind;
}

pub struct TeamDocument<S: Schema> {
    doc: LoroDoc,
    schema: PhantomData<S>,
}

impl<S: Schema> TeamDocument<S> {
    pub fn new(peer: u64) -> Result<Self> {
        let document = Self::bare(peer)?;
        document.put(META, &format!("{}{VERSION_MARK}{SCHEMA_VERSION}", S::KIND.as_str()))?;
        document.commit();
        Ok(document)
    }

    pub fn from_snapshot(peer: u64, snapshot: &[u8]) -> Result<Self> {
        let document = Self::bare(peer)?;
        document.import(snapshot)?;
        Ok(document)
    }

    pub fn snapshot(&self) -> Result<Vec<u8>> {
        self.doc.export(ExportMode::snapshot()).map_err(|_| rejected(TeamDocumentRejection::Encode))
    }

    pub fn all_updates(&self) -> Result<Vec<u8>> {
        self.doc
            .export(ExportMode::all_updates())
            .map_err(|_| rejected(TeamDocumentRejection::Encode))
    }

    pub fn merge(&self, bytes: &[u8]) -> Result<()> {
        self.import(bytes)
    }

    fn bare(peer: u64) -> Result<Self> {
        let doc = LoroDoc::new();
        doc.set_peer_id(peer).map_err(|_| rejected(TeamDocumentRejection::Mutation))?;
        Ok(Self { doc, schema: PhantomData })
    }

    fn import(&self, bytes: &[u8]) -> Result<()> {
        self.doc.import(bytes).map_err(|error| match error {
            LoroError::ImportUpdatesThatDependsOnOutdatedVersion => {
                rejected(TeamDocumentRejection::OutdatedUpdate)
            }
            _ => rejected(TeamDocumentRejection::Decode),
        })?;
        self.verify_schema()
    }

    fn verify_schema(&self) -> Result<()> {
        let prefix = format!("{}{VERSION_MARK}", S::KIND.as_str());
        let versions = self
            .keys(META)
            .iter()
            .map(|mark| {
                mark.strip_prefix(&prefix)
                    .and_then(|version| version.parse::<u32>().ok())
                    .ok_or_else(|| rejected(TeamDocumentRejection::Decode))
            })
            .collect::<Result<Vec<u32>>>()?;
        match versions.into_iter().max() {
            Some(version) if version <= SCHEMA_VERSION => Ok(()),
            Some(_) => Err(rejected(TeamDocumentRejection::UnsupportedSchema)),
            None => Err(rejected(TeamDocumentRejection::Decode)),
        }
    }

    pub(crate) fn put(&self, container: &str, key: &str) -> Result<()> {
        self.doc
            .get_map(container)
            .insert(key, true)
            .map_err(|_| rejected(TeamDocumentRejection::Mutation))?;
        Ok(())
    }

    pub(crate) fn remove(&self, container: &str, key: &str) -> Result<()> {
        self.doc
            .get_map(container)
            .delete(key)
            .map_err(|_| rejected(TeamDocumentRejection::Mutation))
    }

    pub(crate) fn commit(&self) {
        self.doc.commit();
    }

    pub(crate) fn keys(&self, container: &str) -> Vec<String> {
        let mut keys = Vec::new();
        self.doc.get_map(container).for_each(|key, _| keys.push(key.to_owned()));
        keys.sort();
        keys
    }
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
