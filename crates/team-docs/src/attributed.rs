use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use shared_errors::{Error, Result, TeamDocumentRejection};

use crate::GraphDocument;
use crate::identity::{Attribution, ChangeId, DeviceId, DeviceKey};

const SIGNING_DOMAIN: &[u8] = b"gitvane.team-change.v1\0";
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
    pub attribution: Attribution,
    pub ops: Vec<GraphOp>,
    pub reverts: Option<ChangeId>,
    pub signature: Vec<u8>,
}

impl SignedChange {
    fn signing_bytes(
        attribution: &Attribution,
        ops: &[GraphOp],
        reverts: Option<ChangeId>,
    ) -> Vec<u8> {
        let mut out = SIGNING_DOMAIN.to_vec();
        out.extend_from_slice(attribution.device.as_bytes());
        match &attribution.agent {
            Some(agent) => {
                out.push(PRESENT);
                push_text(&mut out, agent);
            }
            None => out.push(ABSENT),
        }
        match reverts {
            Some(id) => {
                out.push(PRESENT);
                out.extend_from_slice(id.as_bytes());
            }
            None => out.push(ABSENT),
        }
        out.extend_from_slice(&(ops.len() as u32).to_be_bytes());
        for op in ops {
            op.encode(&mut out);
        }
        out
    }

    fn sign(
        key: &DeviceKey,
        agent: Option<String>,
        ops: Vec<GraphOp>,
        reverts: Option<ChangeId>,
    ) -> Result<Self> {
        let attribution = Attribution { device: key.device_id(), agent };
        attribution.validate()?;
        let signature = key.sign(&Self::signing_bytes(&attribution, &ops, reverts));
        Ok(Self { attribution, ops, reverts, signature: signature.to_vec() })
    }

    pub fn id(&self) -> ChangeId {
        ChangeId::of(
            &Self::signing_bytes(&self.attribution, &self.ops, self.reverts),
            &self.signature,
        )
    }

    fn verify(&self) -> Result<()> {
        self.attribution.validate()?;
        self.attribution.device.verify(
            &Self::signing_bytes(&self.attribution, &self.ops, self.reverts),
            &self.signature,
        )
    }
}

struct LoggedChange {
    change: SignedChange,
    inverse: Vec<GraphOp>,
}

pub struct AttributedGraph {
    document: GraphDocument,
    trusted: HashSet<DeviceId>,
    log: Vec<ChangeId>,
    entries: HashMap<ChangeId, LoggedChange>,
    reverted: HashSet<ChangeId>,
}

impl AttributedGraph {
    pub fn new(peer: u64, trusted: impl IntoIterator<Item = DeviceId>) -> Result<Self> {
        Ok(Self {
            document: GraphDocument::new(peer)?,
            trusted: trusted.into_iter().collect(),
            log: Vec::new(),
            entries: HashMap::new(),
            reverted: HashSet::new(),
        })
    }

    pub fn document(&self) -> &GraphDocument {
        &self.document
    }

    pub fn changes(&self) -> impl Iterator<Item = &SignedChange> {
        self.log.iter().filter_map(|id| self.entries.get(id)).map(|entry| &entry.change)
    }

    pub fn is_reverted(&self, id: ChangeId) -> bool {
        self.reverted.contains(&id)
    }

    pub fn record(
        &mut self,
        key: &DeviceKey,
        agent: Option<String>,
        ops: Vec<GraphOp>,
    ) -> Result<SignedChange> {
        let change = SignedChange::sign(key, agent, ops, None)?;
        self.apply(change.clone())?;
        Ok(change)
    }

    pub fn revert(
        &mut self,
        key: &DeviceKey,
        agent: Option<String>,
        target: ChangeId,
    ) -> Result<SignedChange> {
        if self.reverted.contains(&target) {
            return Err(rejected(TeamDocumentRejection::AlreadyReverted));
        }
        let entry = self
            .entries
            .get(&target)
            .ok_or_else(|| rejected(TeamDocumentRejection::UnknownChange))?;
        let change = SignedChange::sign(key, agent, entry.inverse.clone(), Some(target))?;
        self.apply(change.clone())?;
        Ok(change)
    }

    pub fn apply(&mut self, change: SignedChange) -> Result<()> {
        if !self.trusted.contains(&change.attribution.device) {
            return Err(rejected(TeamDocumentRejection::UntrustedDevice));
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
            if self.reverted.contains(&target) {
                return Err(rejected(TeamDocumentRejection::AlreadyReverted));
            }
        }
        let mut inverse = Vec::with_capacity(change.ops.len());
        for op in &change.ops {
            inverse.splice(0..0, op.inverse(&self.document)?);
            op.apply(&self.document)?;
        }
        if let Some(target) = change.reverts {
            self.reverted.insert(target);
        }
        self.log.push(id);
        self.entries.insert(id, LoggedChange { change, inverse });
        Ok(())
    }
}
