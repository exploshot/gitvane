use loro::{ExportMode, LoroDoc};
use shared_errors::{Error, Result, TeamDocumentRejection};

const NODES: &str = "nodes";
const EDGES: &str = "edges";
const EDGE_SEPARATOR: &str = "->";

fn rejected(reason: TeamDocumentRejection) -> Error {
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
        Ok(document)
    }

    pub fn snapshot(&self) -> Result<Vec<u8>> {
        self.doc
            .export(ExportMode::shallow_snapshot(&self.doc.state_frontiers()))
            .map_err(|_| rejected(TeamDocumentRejection::Encode))
    }

    pub fn pending_updates(&self) -> Result<Vec<u8>> {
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
        self.doc.commit();
        Ok(())
    }

    pub fn add_edge(&self, from: &str, to: &str) -> Result<()> {
        Self::require_identifier(from)?;
        Self::require_identifier(to)?;
        self.doc
            .get_map(EDGES)
            .insert(&Self::edge_key(from, to), true)
            .map_err(|_| rejected(TeamDocumentRejection::Mutation))?;
        self.doc.commit();
        Ok(())
    }

    pub fn nodes(&self) -> Vec<String> {
        Self::sorted_keys(&self.doc, NODES)
    }

    pub fn edges(&self) -> Vec<(String, String)> {
        Self::sorted_keys(&self.doc, EDGES)
            .into_iter()
            .filter_map(|key| {
                key.split_once(EDGE_SEPARATOR).map(|(from, to)| (from.to_owned(), to.to_owned()))
            })
            .collect()
    }

    fn import(&self, bytes: &[u8]) -> Result<()> {
        self.doc.import(bytes).map_err(|_| rejected(TeamDocumentRejection::Decode))?;
        Ok(())
    }

    fn repair_dangling_edges(&self) -> Result<()> {
        let nodes = self.nodes();
        let dangling: Vec<String> = Self::sorted_keys(&self.doc, EDGES)
            .into_iter()
            .filter(|key| match key.split_once(EDGE_SEPARATOR) {
                Some((from, to)) => {
                    !nodes.iter().any(|node| node == from) || !nodes.iter().any(|node| node == to)
                }
                None => true,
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
