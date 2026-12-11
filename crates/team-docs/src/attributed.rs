use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use shared_errors::{Error, Result, TeamDocumentRejection};

use crate::GraphDocument;
use crate::identity::{Attribution, ChangeId, DeviceId, DeviceKey};

const SIGNING_DOMAIN: &[u8] = b"gitvane.team-change.v2\0";
const NONCE_BYTES: usize = 16;
pub const MAX_CHANGE_OPS: usize = 4096;
pub const MAX_DOCUMENT_BYTES: usize = 256;
const ABSENT: u8 = 0;
const PRESENT: u8 = 1;
const OP_ADD_NODE: u8 = 1;
const OP_REMOVE_NODE: u8 = 2;
const OP_ADD_EDGE: u8 = 3;
const OP_REMOVE_EDGE: u8 = 4;

fn rejected(reason: TeamDocumentRejection) -> Error {
    Error::TeamDocument { reason }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum GraphOp {
    AddNode(String),
    RemoveNode(String),
    AddEdge(String, String),
    RemoveEdge(String, String),
}

impl GraphOp {
    fn encode(&self, out: &mut Vec<u8>) {
        match self {
            Self::AddNode(node) => {
                out.push(OP_ADD_NODE);
                push_text(out, node);
            }
            Self::RemoveNode(node) => {
                out.push(OP_REMOVE_NODE);
                push_text(out, node);
            }
            Self::AddEdge(from, to) => {
                out.push(OP_ADD_EDGE);
                push_text(out, from);
                push_text(out, to);
            }
            Self::RemoveEdge(from, to) => {
                out.push(OP_REMOVE_EDGE);
                push_text(out, from);
                push_text(out, to);
            }
        }
    }

    fn apply(&self, document: &GraphDocument) -> Result<()> {
        match self {
            Self::AddNode(node) => document.add_node(node),
            Self::RemoveNode(node) => document.remove_node(node),
            Self::AddEdge(from, to) => document.add_edge(from, to),
            Self::RemoveEdge(from, to) => document.remove_edge(from, to),
        }
    }

    fn inverse(&self, document: &GraphDocument) -> Result<Vec<GraphOp>> {
        let nodes = document.nodes();
        let edges = document.edges()?;
        Ok(match self {
            Self::AddNode(node) if !nodes.contains(node) => vec![Self::RemoveNode(node.clone())],
            Self::RemoveNode(node) if nodes.contains(node) => {
                let mut restore = vec![Self::AddNode(node.clone())];
                restore.extend(
                    edges
                        .into_iter()
                        .filter(|(from, to)| from == node || to == node)
                        .map(|(from, to)| Self::AddEdge(from, to)),
                );
                restore
            }
            Self::AddEdge(from, to) if !edges.contains(&(from.clone(), to.clone())) => {
                vec![Self::RemoveEdge(from.clone(), to.clone())]
            }
            Self::RemoveEdge(from, to) if edges.contains(&(from.clone(), to.clone())) => {
                vec![Self::AddEdge(from.clone(), to.clone())]
            }
            _ => Vec::new(),
        })
    }
}

fn push_text(out: &mut Vec<u8>, text: &str) {
    out.extend_from_slice(&(text.len() as u32).to_be_bytes());
    out.extend_from_slice(text.as_bytes());
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedChange {
    pub document: String,
    pub attribution: Attribution,
    pub ops: Vec<GraphOp>,
    pub reverts: Option<ChangeId>,
    pub nonce: [u8; NONCE_BYTES],
    pub signature: Vec<u8>,
}

impl SignedChange {
    fn signing_bytes(&self) -> Vec<u8> {
        let mut out = SIGNING_DOMAIN.to_vec();
        push_text(&mut out, &self.document);
        out.extend_from_slice(self.attribution.device.as_bytes());
        match &self.attribution.agent {
            Some(agent) => {
                out.push(PRESENT);
                push_text(&mut out, agent);
            }
            None => out.push(ABSENT),
        }
        match self.reverts {
            Some(id) => {
                out.push(PRESENT);
                out.extend_from_slice(id.as_bytes());
            }
            None => out.push(ABSENT),
        }
        out.extend_from_slice(&self.nonce);
        out.extend_from_slice(&(self.ops.len() as u32).to_be_bytes());
        for op in &self.ops {
            op.encode(&mut out);
        }
        out
    }

    pub fn sign(
        key: &DeviceKey,
        document: &str,
        agent: Option<String>,
        ops: Vec<GraphOp>,
        reverts: Option<ChangeId>,
    ) -> Result<Self> {
        let mut nonce = [0_u8; NONCE_BYTES];
        getrandom::fill(&mut nonce).map_err(|_| rejected(TeamDocumentRejection::KeyUnavailable))?;
        let mut change = Self {
            document: document.to_owned(),
            attribution: Attribution { device: key.device_id(), agent },
            ops,
            reverts,
            nonce,
            signature: Vec::new(),
        };
        change.validate_shape()?;
        change.signature = key.sign(&change.signing_bytes()).to_vec();
        Ok(change)
    }

    pub fn id(&self) -> ChangeId {
        ChangeId::of(&self.signing_bytes(), &self.signature)
    }

    fn validate_shape(&self) -> Result<()> {
        self.attribution.validate()?;
        if self.document.is_empty() || self.document.len() > MAX_DOCUMENT_BYTES {
            return Err(rejected(TeamDocumentRejection::InvalidIdentifier));
        }
        if self.ops.len() > MAX_CHANGE_OPS {
            return Err(rejected(TeamDocumentRejection::TooLarge));
        }
        Ok(())
    }

    fn verify(&self) -> Result<()> {
        self.validate_shape()?;
        self.attribution.device.verify(&self.signing_bytes(), &self.signature)
    }
}

struct LoggedChange {
    change: SignedChange,
    inverse: Vec<GraphOp>,
    skipped: bool,
}

pub struct AttributedGraph {
    name: String,
    document: GraphDocument,
    trusted: HashSet<DeviceId>,
    log: Vec<ChangeId>,
    entries: HashMap<ChangeId, LoggedChange>,
    reverted_by: HashMap<ChangeId, ChangeId>,
}

impl AttributedGraph {
    pub fn new(name: &str, peer: u64, trusted: impl IntoIterator<Item = DeviceId>) -> Result<Self> {
        Ok(Self {
            name: name.to_owned(),
            document: GraphDocument::new(peer)?,
            trusted: trusted.into_iter().collect(),
            log: Vec::new(),
            entries: HashMap::new(),
            reverted_by: HashMap::new(),
        })
    }

    pub fn document(&self) -> &GraphDocument {
        &self.document
    }

    pub fn changes(&self) -> impl Iterator<Item = &SignedChange> {
        self.log.iter().filter_map(|id| self.entries.get(id)).map(|entry| &entry.change)
    }

    pub fn is_reverted(&self, id: ChangeId) -> bool {
        self.reverted_by.contains_key(&id)
    }

    pub fn is_skipped(&self, id: ChangeId) -> bool {
        self.entries.get(&id).is_some_and(|entry| entry.skipped)
    }

    pub fn revert(
        &mut self,
        key: &DeviceKey,
        agent: Option<String>,
        target: ChangeId,
    ) -> Result<SignedChange> {
        if self.reverted_by.contains_key(&target) {
            return Err(rejected(TeamDocumentRejection::AlreadyReverted));
        }
        let entry = self
            .entries
            .get(&target)
            .ok_or_else(|| rejected(TeamDocumentRejection::UnknownChange))?;
        if entry.skipped {
            return Err(rejected(TeamDocumentRejection::AlreadyReverted));
        }
        let change =
            SignedChange::sign(key, &self.name, agent, entry.inverse.clone(), Some(target))?;
        self.apply(change.clone())?;
        Ok(change)
    }

    pub fn apply(&mut self, change: SignedChange) -> Result<()> {
        if !self.trusted.contains(&change.attribution.device) {
            return Err(rejected(TeamDocumentRejection::UntrustedDevice));
        }
        self.replay(change)
    }

    pub fn replay(&mut self, change: SignedChange) -> Result<()> {
        if change.document != self.name {
            return Err(rejected(TeamDocumentRejection::DocumentMismatch));
        }
        change.verify()?;
        let id = change.id();
        if self.entries.contains_key(&id) {
            return Ok(());
        }
        if let Some(target) = change.reverts {
            if !self.entries.contains_key(&target) {
                return Err(rejected(TeamDocumentRejection::UnknownChange));
            }
            if let Some(&incumbent) = self.reverted_by.get(&target) {
                return self.settle_duplicate_revert(change, id, target, incumbent);
            }
            if self.is_skipped(target) {
                self.log.push(id);
                self.entries
                    .insert(id, LoggedChange { change, inverse: Vec::new(), skipped: true });
                return Ok(());
            }
        }
        let mut inverse = Vec::with_capacity(change.ops.len());
        if let Err(error) = self.apply_ops(&change.ops, &mut inverse) {
            for op in &inverse {
                op.apply(&self.document)?;
            }
            return Err(error);
        }
        if let Some(target) = change.reverts {
            self.reverted_by.insert(target, id);
            if let Some(original) = self.entries.get(&target).and_then(|e| e.change.reverts) {
                self.reverted_by.remove(&original);
            }
        }
        self.log.push(id);
        self.entries.insert(id, LoggedChange { change, inverse, skipped: false });
        Ok(())
    }

    fn settle_duplicate_revert(
        &mut self,
        change: SignedChange,
        id: ChangeId,
        target: ChangeId,
        incumbent: ChangeId,
    ) -> Result<()> {
        if id.as_bytes() > incumbent.as_bytes() {
            self.log.push(id);
            self.entries.insert(id, LoggedChange { change, inverse: Vec::new(), skipped: true });
            return Ok(());
        }
        let displaced = self
            .entries
            .get(&incumbent)
            .ok_or_else(|| rejected(TeamDocumentRejection::UnknownChange))?;
        let displaced_ops = displaced.change.ops.clone();
        let displaced_inverse = displaced.inverse.clone();
        for op in &displaced_inverse {
            op.apply(&self.document)?;
        }
        let mut inverse = Vec::with_capacity(change.ops.len());
        if let Err(error) = self.apply_ops(&change.ops, &mut inverse) {
            for op in &inverse {
                op.apply(&self.document)?;
            }
            for op in &displaced_ops {
                op.apply(&self.document)?;
            }
            return Err(error);
        }
        if let Some(entry) = self.entries.get_mut(&incumbent) {
            entry.inverse = Vec::new();
            entry.skipped = true;
        }
        self.reverted_by.insert(target, id);
        self.log.push(id);
        self.entries.insert(id, LoggedChange { change, inverse, skipped: false });
        Ok(())
    }

    fn apply_ops(&self, ops: &[GraphOp], inverse: &mut Vec<GraphOp>) -> Result<()> {
        for op in ops {
            let step = op.inverse(&self.document)?;
            op.apply(&self.document)?;
            inverse.splice(0..0, step);
        }
        Ok(())
    }
}
