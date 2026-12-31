mod attributed;
mod authored;
mod code_notes;
mod document;
mod generation;
mod identity;
mod multiplan;
mod presence;
mod read_marks;
mod review_state;
mod review_threads;
mod signed_update;
mod space;
mod threads;
mod weekly_totals;

pub use attributed::{AttributedGraph, GraphOp, SignedChange};
pub use code_notes::{
    AuthoredCodeNote, CodeNote, CodeNotes, CodeNotesDocument, MAX_CODE_NOTE_TEXT_BYTES,
    MAX_CODE_NOTES, MAX_CODE_NOTES_BYTES,
};
pub use identity::{
    Attribution, ChangeId, DeviceId, DeviceKey, KeyVault, MAX_AGENT_BYTES, device_hex, devices_hex,
    encode_hex,
};
use loro::LoroDoc;
use shared_errors::{Error, Result, TeamDocumentRejection};
pub use signed_update::SignedUpdate;
pub use space::{
    Acceptance, AdmissionCode, Anchor, AnchoredPoint, CodeIndexPart, DeviceCode, DocumentIdentity,
    EntryHeader, LivePresence, MAX_ENTRY_BYTES, MAX_PAYLOAD_BYTES, MAX_SPACE_DEVICES, MemberId,
    PRESENCE_FRAME_BYTES, PresenceFrame, RecordChange, RecordId, RecoveryKey, RelayedPresence,
    Seat, SharedCodeBlob, SharedCodeChunk, SpaceChange, SpaceEntry, SpaceId, SpaceIdentity,
    SpaceKeys, UpdateForm, UpdateOrigin, VerifiedUpdate, refuse,
};
pub use zeroize::Zeroizing;

use crate::document::{
    export_snapshot, export_updates, merge_verified, mutation_failed, new_doc, sorted_keys,
    verify_roots,
};

pub use document::{
    ContainerShape, HeldOperations, NAME_SEPARATOR, Records, ReplicaDocument, SCHEMA_VERSION,
    Schema, TeamDocument, TeamDocumentKind, open_document, open_replica,
};
pub use generation::{
    REVIEW_ROTATION_BYTES, ReviewCarry, carry_review, give_back_review, has_outgrown_review,
};
pub use multiplan::{
    MAX_PLAN_MINUTES, MAX_PROGRAMME_ID_BYTES, MAX_PROGRAMME_PLANS, MAX_PROGRAMME_RECORDS,
    MAX_PROGRAMME_STEPS, MAX_PROGRAMME_TEXT_BYTES, Multiplan, MultiplanDocument,
    PROGRAMME_FACTS_INTERVAL_MS, PROGRAMME_HISTORY_SHARE, PROGRAMME_ROTATION_BYTES, PlanFacts,
    Programme, ProgrammeDependency, ProgrammeGroup, ProgrammeOutline, ProgrammePlan,
    ProgrammeStatement, ProgrammeStep, ReportedDependency, ReportedFacts, ReportedPlan,
    StateOutcome, dependency_columns,
};
pub use presence::PresenceStore;
pub use read_marks::{ReadMarks, ReadMarksDocument};
pub use review_state::{ReviewState, ReviewStateDocument, ReviewVerdict};
pub use review_threads::{
    CommentMeta, MAX_COMMENT_BODY_BYTES, MAX_COMMENTS_PER_THREAD, MAX_REVIEW_THREADS, ReviewThread,
    ReviewThreadComment, ReviewThreadDocument, ThreadAnchor, Threads,
};
pub use threads::{
    MAX_PROVIDER_THREAD_BYTES, PostBackRequest, ProviderMirror, ProviderThread, ThreadComment,
    ThreadDocument, ThreadOrigin, ThreadRecord,
};
pub use weekly_totals::{
    DeviceWeeklyTotal, WEEK_MS, WeeklyRepository, WeeklyTotal, WeeklyTotals, WeeklyTotalsDocument,
    week_start_ms,
};

pub const MAX_PRESENCE_PAYLOAD_BYTES: usize = 4096;

pub trait PresenceExchange: Send + Sync + 'static {
    fn trusted_devices(&self) -> shared_errors::Result<Vec<String>>;
    fn outgoing(&self, document: &str) -> shared_errors::Result<Option<Vec<u8>>>;
    fn reply(&self, document: &str) -> shared_errors::Result<Vec<u8>>;
    fn receive(&self, document: &str, from: &DeviceId, payload: &[u8])
    -> shared_errors::Result<()>;

    fn admits(&self, _device: &DeviceId) -> shared_errors::Result<bool> {
        Ok(false)
    }

    fn hear(&self, _from: &DeviceId, _frame: &[u8]) -> shared_errors::Result<()> {
        Ok(())
    }

    fn gone(&self, _device: &DeviceId) -> shared_errors::Result<()> {
        Ok(())
    }
}

const NODES: &str = "nodes";
const EDGES: &str = "edges";
const EDGE_SEPARATOR: &str = "->";

pub fn rejected(reason: TeamDocumentRejection) -> Error {
    Error::TeamDocument { reason }
}

pub struct GraphDocument {
    doc: LoroDoc,
}

impl GraphDocument {
    pub fn new(peer: u64) -> Result<Self> {
        Ok(Self { doc: new_doc(peer)? })
    }

    pub fn from_snapshot(peer: u64, snapshot: &[u8]) -> Result<Self> {
        let document = Self::new(peer)?;
        document.merge(snapshot)?;
        Ok(document)
    }

    pub fn snapshot(&self) -> Result<Vec<u8>> {
        export_snapshot(&self.doc)
    }

    pub fn all_updates(&self) -> Result<Vec<u8>> {
        export_updates(&self.doc)
    }

    pub fn merge(&self, bytes: &[u8]) -> Result<()> {
        merge_verified(&self.doc, &[bytes], |doc| {
            verify_roots(doc, &[NODES, EDGES], true)?;
            for node in sorted_keys(doc, NODES) {
                Self::require_identifier(&node)?;
            }
            for edge in sorted_keys(doc, EDGES) {
                let (from, to) = Self::split_edge(&edge)?;
                Self::require_identifier(from)?;
                Self::require_identifier(to)?;
                if from == to {
                    return Err(rejected(TeamDocumentRejection::SelfEdge));
                }
            }
            Ok(())
        })?;
        self.repair_dangling_edges()
    }

    pub fn add_node(&self, node: &str) -> Result<()> {
        Self::require_identifier(node)?;
        self.doc.get_map(NODES).insert(node, true).map_err(mutation_failed)?;
        self.doc.commit();
        Ok(())
    }

    pub fn remove_node(&self, node: &str) -> Result<()> {
        self.doc.get_map(NODES).delete(node).map_err(mutation_failed)?;
        let edges = self.doc.get_map(EDGES);
        for key in sorted_keys(&self.doc, EDGES) {
            let (from, to) = Self::split_edge(&key)?;
            if from == node || to == node {
                edges.delete(&key).map_err(mutation_failed)?;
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
        self.doc.get_map(EDGES).insert(&Self::edge_key(from, to), true).map_err(mutation_failed)?;
        self.doc.commit();
        Ok(())
    }

    pub fn remove_edge(&self, from: &str, to: &str) -> Result<()> {
        self.doc.get_map(EDGES).delete(&Self::edge_key(from, to)).map_err(mutation_failed)?;
        self.doc.commit();
        Ok(())
    }

    pub fn nodes(&self) -> Vec<String> {
        sorted_keys(&self.doc, NODES)
    }

    pub fn edges(&self) -> Result<Vec<(String, String)>> {
        sorted_keys(&self.doc, EDGES)
            .iter()
            .map(|key| Self::split_edge(key).map(|(from, to)| (from.to_owned(), to.to_owned())))
            .collect()
    }

    fn repair_dangling_edges(&self) -> Result<()> {
        let nodes = self.nodes();
        let mut dangling = Vec::new();
        for key in sorted_keys(&self.doc, EDGES) {
            let (from, to) = Self::split_edge(&key)?;
            if !Self::contains(&nodes, from) || !Self::contains(&nodes, to) {
                dangling.push(key);
            }
        }
        if dangling.is_empty() {
            return Ok(());
        }
        let edges = self.doc.get_map(EDGES);
        for key in &dangling {
            edges.delete(key).map_err(mutation_failed)?;
        }
        self.doc.commit();
        Ok(())
    }

    fn require_identifier(identifier: &str) -> Result<()> {
        if identifier.is_empty() || identifier.contains(EDGE_SEPARATOR) {
            return Err(rejected(TeamDocumentRejection::invalid_identifier(identifier)));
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
}
