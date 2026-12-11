mod attributed;
mod document;
mod identity;
mod multiplan;
mod read_marks;
mod review_state;
mod review_threads;
mod threads;

pub use attributed::{AttributedGraph, GraphOp, SignedChange};
pub use identity::{Attribution, ChangeId, DeviceId, DeviceKey, KeyVault};
use loro::{ExportMode, LoroDoc, LoroError};
use shared_errors::{Error, Result, TeamDocumentRejection};

pub use document::{
    ContainerShape, MAX_DOCUMENT_BYTES, NAME_SEPARATOR, ReplicaDocument, SCHEMA_VERSION, Schema,
    TeamDocument, TeamDocumentKind, open_document,
};
pub use multiplan::{Multiplan, MultiplanDocument, MultiplanMember};
pub use read_marks::{ReadMarks, ReadMarksDocument};
pub use review_state::{ReviewState, ReviewStateDocument, ReviewVerdict};
pub use review_threads::{
    CommentMeta, MAX_COMMENT_BODY_BYTES, MAX_COMMENTS_PER_THREAD, MAX_REVIEW_THREADS, ReviewThread,
    ReviewThreadComment, ReviewThreadDocument, ThreadAnchor, Threads,
};
pub use threads::{
    PostBackRequest, ProviderThread, ThreadComment, ThreadDocument, ThreadOrigin, ThreadRecord,
};

const NODES: &str = "nodes";
const EDGES: &str = "edges";
const EDGE_SEPARATOR: &str = "->";

pub(crate) fn rejected(reason: TeamDocumentRejection) -> Error {
    Error::TeamDocument { reason }
}

pub struct GraphDocument {
    doc: LoroDoc,
}

impl GraphDocument {
    pub fn new(peer: u64) -> Result<Self> {
        let doc = LoroDoc::new();
        doc.set_peer_id(peer).map_err(|_| rejected(TeamDocumentRejection::Mutation))?;
        Ok(Self { doc })
    }

    pub fn from_snapshot(peer: u64, snapshot: &[u8]) -> Result<Self> {
        let document = Self::new(peer)?;
        document.import(snapshot)?;
        document.repair_dangling_edges()?;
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
        self.import(bytes)?;
        self.repair_dangling_edges()
    }

    pub fn add_node(&self, node: &str) -> Result<()> {
        Self::require_identifier(node)?;
        self.doc
            .get_map(NODES)
            .insert(node, true)
            .map_err(|_| rejected(TeamDocumentRejection::Mutation))?;
        self.doc.commit();
        Ok(())
    }

    pub fn remove_node(&self, node: &str) -> Result<()> {
        self.doc
            .get_map(NODES)
            .delete(node)
            .map_err(|_| rejected(TeamDocumentRejection::Mutation))?;
        let edges = self.doc.get_map(EDGES);
        for key in Self::sorted_keys(&self.doc, EDGES) {
            let (from, to) = Self::split_edge(&key)?;
            if from == node || to == node {
                edges.delete(&key).map_err(|_| rejected(TeamDocumentRejection::Mutation))?;
            }
        }
        self.doc.commit();
        Ok(())
    }

    pub fn add_edge(&self, from: &str, to: &str) -> Result<()> {
        Self::require_identifier(from)?;
        Self::require_identifier(to)?;
        if from == to {
            return Err(rejected(TeamDocumentRejection::SelfEdge));
        }
        let nodes = self.nodes();
        if !Self::contains(&nodes, from) || !Self::contains(&nodes, to) {
            return Err(rejected(TeamDocumentRejection::MissingEndpoint));
        }
        self.doc
            .get_map(EDGES)
            .insert(&Self::edge_key(from, to), true)
            .map_err(|_| rejected(TeamDocumentRejection::Mutation))?;
        self.doc.commit();
        Ok(())
    }

    pub fn remove_edge(&self, from: &str, to: &str) -> Result<()> {
        self.doc
            .get_map(EDGES)
            .delete(&Self::edge_key(from, to))
            .map_err(|_| rejected(TeamDocumentRejection::Mutation))?;
        self.doc.commit();
        Ok(())
    }

    pub fn nodes(&self) -> Vec<String> {
        Self::sorted_keys(&self.doc, NODES)
    }

    pub fn edges(&self) -> Result<Vec<(String, String)>> {
        Self::sorted_keys(&self.doc, EDGES)
            .iter()
            .map(|key| Self::split_edge(key).map(|(from, to)| (from.to_owned(), to.to_owned())))
            .collect()
    }

    fn import(&self, bytes: &[u8]) -> Result<()> {
        self.doc.import(bytes).map_err(|error| match error {
            LoroError::ImportUpdatesThatDependsOnOutdatedVersion => {
                rejected(TeamDocumentRejection::OutdatedUpdate)
            }
            _ => rejected(TeamDocumentRejection::Decode),
        })?;
        Ok(())
    }

    fn repair_dangling_edges(&self) -> Result<()> {
        let nodes = self.nodes();
        let dangling: Vec<String> = Self::sorted_keys(&self.doc, EDGES)
            .into_iter()
            .filter(|key| match Self::split_edge(key) {
                Ok((from, to)) => !Self::contains(&nodes, from) || !Self::contains(&nodes, to),
                Err(_) => true,
            })
            .collect();
        if dangling.is_empty() {
            return Ok(());
        }
        let edges = self.doc.get_map(EDGES);
        for key in &dangling {
            edges.delete(key).map_err(|_| rejected(TeamDocumentRejection::Mutation))?;
        }
        self.doc.commit();
        Ok(())
    }

    fn require_identifier(identifier: &str) -> Result<()> {
        if identifier.is_empty() || identifier.contains(EDGE_SEPARATOR) {
            return Err(rejected(TeamDocumentRejection::InvalidIdentifier));
        }
        Ok(())
    }

    fn split_edge(key: &str) -> Result<(&str, &str)> {
        key.split_once(EDGE_SEPARATOR).ok_or_else(|| rejected(TeamDocumentRejection::MalformedEdge))
    }

    fn contains(sorted: &[String], identifier: &str) -> bool {
        sorted.binary_search_by(|node| node.as_str().cmp(identifier)).is_ok()
    }

    fn edge_key(from: &str, to: &str) -> String {
        format!("{from}{EDGE_SEPARATOR}{to}")
    }

    fn sorted_keys(doc: &LoroDoc, container: &str) -> Vec<String> {
        let mut keys = Vec::new();
        doc.get_map(container).for_each(|key, _| keys.push(key.to_owned()));
        keys.sort();
        keys
    }
}
