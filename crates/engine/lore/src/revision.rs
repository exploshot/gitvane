use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use shared_errors::Error;

use crate::MAX_FILE_BYTES;
use crate::read::{Budget, array, too_large, u16_at, u32_at, u64_at, unreadable};
use crate::store::{Hash, Id, Store};

const STATE_MAGIC: u32 = 0xD37A_208E;
const STATE_FORMATS: std::ops::RangeInclusive<u32> = 1..=3;
const STATE_BYTES: usize = 320;
const TREE_MAGIC: u32 = 0x3C71_BF05;
const TREE_FORMAT: u32 = 1;
const TREE_BYTES: usize = 288;
const METADATA_MAGIC: u32 = 0x6D65_7461;
const METADATA_VERSION: u32 = 1;
const METADATA_HEADER_BYTES: usize = 8;
const METADATA_ITEM_BYTES: usize = 12;
const MAX_METADATA_BYTES: u64 = 64 * 1024;
const MAX_HEADER_BYTES: u64 = 4096;
const HASH_BYTES: usize = 32;
const MAX_TREE_BLOCKS: usize = 4096;
const MAX_TREE_NODES: usize = 2_000_000;
const MAX_TREE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_PATH_DEPTH: usize = 256;
const MAX_NAME_BYTES: usize = 1000;
const MAX_NAME_TABLE_BYTES: u64 = 4 * 1024 * 1024;
const NODES_PER_BLOCK: u32 = 512;
const BLOCK_HEADER_BYTES: usize = 128;
const NODE_BYTES: usize = 96;
const BLOCK_BYTES: usize = BLOCK_HEADER_BYTES + NODES_PER_BLOCK as usize * NODE_BYTES;
const BLOCK_VERSION: u32 = 1;
const ROOT_NODE: u32 = 0;
const NO_NODE: u32 = u32::MAX;
const FILE_NODE: u16 = 0b1;
const LINK_NODE: u16 = 0b10;
const DIRTY: u16 = 0b1000;
const STAGED: u16 = 0b1_0000;
const ADDED: u16 = 0b100_0000;
const DELETED: u16 = 0b1000_0000;
const MOVED: u16 = 0b1_0000_0000;
const CONFLICT: u16 = 0b1100_0001_0000;
const RESOLVED: u16 = 0b1_1100_0001_0000;

pub(crate) struct State {
    pub(crate) number: u64,
    pub(crate) parents: [Hash; 2],
    tree: Hash,
    metadata: Hash,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct FileNode {
    pub(crate) content: Hash,
    pub(crate) id: Id,
    pub(crate) size: u64,
    pub(crate) mode: u16,
    pub(crate) marks: u16,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct LoreLink {
    pub path: String,
    pub repository: Id,
    pub revision: Hash,
    pub folder: u32,
}

pub(crate) type Files = BTreeMap<String, FileNode>;

fn metadata_ends() -> Error {
    unreadable("revision metadata ends early")
}

impl State {
    pub(crate) fn parent_hashes(&self) -> Vec<Hash> {
        let [first, second] = self.parents;
        let second = Some(second).filter(|second| *second != first);
        [Some(first), second]
            .into_iter()
            .flatten()
            .filter(|parent| *parent != Hash::default())
            .collect()
    }

    pub(crate) fn load(store: &Store<'_>, revision: &Hash) -> Result<Self, Error> {
        let bytes = store.content(revision, MAX_HEADER_BYTES)?;
        if bytes.len() < STATE_BYTES || u32_at(&bytes, 0)? != STATE_MAGIC {
            return Err(unreadable("this is not a revision"));
        }
        let format = u32_at(&bytes, 4)?;
        if !STATE_FORMATS.contains(&format) {
            return Err(unreadable(format!("unknown revision format {format}")));
        }
        Ok(Self {
            number: u64_at(&bytes, 24)?,
            parents: [array(&bytes, 32)?, array(&bytes, 64)?],
            tree: array(&bytes, 96)?,
            metadata: array(&bytes, 128)?,
        })
    }

    pub(crate) fn metadata(&self, store: &Store<'_>) -> Result<HashMap<Vec<u8>, Vec<u8>>, Error> {
        let mut values = HashMap::new();
        let bytes = store.content(&self.metadata, MAX_METADATA_BYTES)?;
        if bytes.is_empty() {
            return Ok(values);
        }
        if u32_at(&bytes, 0)? != METADATA_MAGIC || u32_at(&bytes, 4)? != METADATA_VERSION {
            return Err(unreadable("unknown revision metadata"));
        }
        let mut rest = bytes.get(METADATA_HEADER_BYTES..).ok_or_else(metadata_ends)?;
        while !rest.is_empty() {
            let key = u32_at(rest, 0)? as usize;
            let value = u32_at(rest, 4)? as usize;
            let body = rest.get(METADATA_ITEM_BYTES..).ok_or_else(metadata_ends)?;
            let (key, body) = body.split_at_checked(key).ok_or_else(metadata_ends)?;
            let (value, next) = body.split_at_checked(value).ok_or_else(metadata_ends)?;
            values.insert(key.to_vec(), value.to_vec());
            rest = next;
        }
        Ok(values)
    }

    pub(crate) fn files(&self, store: &Store<'_>) -> Result<Files, Error> {
        let mut files = Files::new();
        self.walk(store, |path, node, above| {
            if node.flags & FILE_NODE != 0 {
                let file = FileNode { marks: marks(node.flags, above), ..node.file };
                if !file.is_deleted() || !files.contains_key(&path) {
                    files.insert(path, file);
                }
            }
        })?;
        Ok(files)
    }

    pub(crate) fn links(&self, store: &Store<'_>) -> Result<BTreeSet<LoreLink>, Error> {
        let mut links = BTreeSet::new();
        self.walk(store, |path, node, _| {
            if node.flags & LINK_NODE != 0 {
                let FileNode { id: repository, content: revision, .. } = node.file;
                links.insert(LoreLink { path, repository, revision, folder: node.child });
            }
        })?;
        Ok(links)
    }

    fn walk(
        &self,
        store: &Store<'_>,
        mut visit: impl FnMut(String, &Node, u16),
    ) -> Result<(), Error> {
        if self.tree == Hash::default() {
            return Ok(());
        }
        let mut tree = Tree::load(store, &self.tree)?;
        let mut seen = HashSet::new();
        let mut directories = Vec::new();
        if let Some(root) = tree.node(ROOT_NODE)? {
            directories.push((root.child, String::new(), 0, 0));
        }
        while let Some((first, prefix, depth, above)) = directories.pop() {
            let mut next = first;
            while next != ROOT_NODE && next != NO_NODE {
                if seen.len() >= MAX_TREE_NODES {
                    return Err(too_large("the tree has too many entries"));
                }
                if !seen.insert(next) {
                    return Err(unreadable("the tree runs in a circle"));
                }
                let node = tree.node(next)?.ok_or_else(|| unreadable("a tree entry is missing"))?;
                let path = format!("{prefix}{}", node.name);
                tree.budget.take(path.len())?;
                if node.flags & (FILE_NODE | LINK_NODE) == 0 {
                    if depth >= MAX_PATH_DEPTH {
                        return Err(too_large("the tree is too deep"));
                    }
                    let below = match node.flags & (DELETED | MOVED) {
                        action if node.flags & STAGED != 0 && action != 0 => STAGED | action,
                        _ => above,
                    };
                    directories.push((node.child, format!("{path}/"), depth + 1, below));
                }
                visit(path, &node, above);
                next = node.sibling;
            }
        }
        Ok(())
    }
}

impl FileNode {
    fn has(&self, marks: u16) -> bool {
        self.marks & marks == marks
    }

    pub(crate) fn is_staged(&self) -> bool {
        self.has(STAGED)
    }

    pub(crate) fn is_conflicted(&self) -> bool {
        self.has(CONFLICT) && !self.has(RESOLVED)
    }

    pub(crate) fn bytes(&self, store: &Store<'_>) -> Result<Vec<u8>, Error> {
        if self.size > MAX_FILE_BYTES {
            return Err(too_large(format!("the file has {} bytes", self.size)));
        }
        store.content(&self.content, MAX_FILE_BYTES)
    }

    fn is_deleted(&self) -> bool {
        self.has(STAGED | DELETED)
    }
}

fn marks(own: u16, above: u16) -> u16 {
    let decided = own & STAGED != 0 || own & (DIRTY | ADDED) == DIRTY | ADDED;
    if decided { own } else { own | above }
}

pub(crate) fn index(head: &Files, staged: Files) -> Files {
    let by_id: HashMap<Id, &String> = head
        .iter()
        .filter(|(_, node)| node.id != Id::default())
        .map(|(path, node)| (node.id, path))
        .collect();
    let mut index = Files::new();
    for (path, node) in staged {
        if node.is_deleted() {
            continue;
        }
        if node.is_staged() {
            index.insert(path, node);
            continue;
        }
        if node.has(DIRTY | ADDED) {
            continue;
        }
        let stays = head.get(&path).is_some_and(|held| held.id == node.id);
        let committed = match by_id.get(&node.id) {
            Some(from) if !stays => (*from).clone(),
            _ => path,
        };
        if let Some(held) = head.get(&committed) {
            index.entry(committed).or_insert(*held);
        }
    }
    index
}

struct Block {
    nodes: Vec<u8>,
    names: Vec<u8>,
}

struct Tree<'a> {
    store: &'a Store<'a>,
    addresses: Vec<u8>,
    blocks: HashMap<usize, Block>,
    budget: Budget,
}

struct Node {
    flags: u16,
    child: u32,
    sibling: u32,
    name: String,
    file: FileNode,
}

impl<'a> Tree<'a> {
    fn load(store: &'a Store<'a>, hash: &Hash) -> Result<Self, Error> {
        let bytes = store.content(hash, MAX_HEADER_BYTES)?;
        if bytes.len() < TREE_BYTES
            || u32_at(&bytes, 0)? != TREE_MAGIC
            || u32_at(&bytes, 4)? != TREE_FORMAT
        {
            return Err(unreadable("unknown tree format"));
        }
        if u32_at(&bytes, 12)? as usize > MAX_TREE_BLOCKS {
            return Err(too_large("the tree has too many blocks"));
        }
        let limit = (MAX_TREE_BLOCKS * HASH_BYTES) as u64;
        let addresses = store.content(&array(&bytes, 64)?, limit)?;
        let budget = Budget::new(MAX_TREE_BYTES, "the tree needs too much memory");
        Ok(Self { store, addresses, blocks: HashMap::new(), budget })
    }

    fn block(&self, index: usize) -> Result<Option<Block>, Error> {
        let hash: Hash = match self.addresses.get(index * HASH_BYTES..) {
            Some(rest) if !rest.is_empty() => array(rest, 0)?,
            _ => return Ok(None),
        };
        if hash == Hash::default() {
            return Ok(None);
        }
        let nodes = self.store.content(&hash, BLOCK_BYTES as u64)?;
        if nodes.len() != BLOCK_BYTES || u32_at(&nodes, 20)? != BLOCK_VERSION {
            return Err(unreadable("unknown tree block format"));
        }
        let names = self.store.content(&array(&nodes, 32)?, MAX_NAME_TABLE_BYTES)?;
        Ok(Some(Block { nodes, names }))
    }

    fn node(&mut self, id: u32) -> Result<Option<Node>, Error> {
        let index = (id / NODES_PER_BLOCK) as usize;
        if !self.blocks.contains_key(&index)
            && let Some(block) = self.block(index)?
        {
            self.budget.take(block.nodes.len() + block.names.len())?;
            self.blocks.insert(index, block);
        }
        let Some(block) = self.blocks.get(&index) else {
            return Ok(None);
        };
        let start = BLOCK_HEADER_BYTES + (id % NODES_PER_BLOCK) as usize * NODE_BYTES;
        let record: [u8; NODE_BYTES] = array(&block.nodes, start)?;
        let name = if id == ROOT_NODE {
            String::new()
        } else {
            name(&block.names, u32_at(&record, 20)?, u32_at(&record, 24)?)?
        };
        Ok(Some(Node {
            flags: u16_at(&record, 0)?,
            child: u32_at(&record, 8)?,
            sibling: u32_at(&record, 16)?,
            name,
            file: FileNode {
                content: array(&record, 48)?,
                id: array(&record, 80)?,
                size: u64_at(&record, 40)?,
                mode: u16_at(&record, 2)?,
                marks: 0,
            },
        }))
    }
}

fn name(names: &[u8], offset: u32, length: u32) -> Result<String, Error> {
    let invalid = || unreadable("a tree entry has an invalid name");
    let (offset, length) = (offset as usize, length as usize);
    if length == 0 || length > MAX_NAME_BYTES {
        return Err(invalid());
    }
    let bytes = names.get(offset..).and_then(|rest| rest.get(..length)).ok_or_else(invalid)?;
    let name = std::str::from_utf8(bytes).map_err(|_| invalid())?;
    if name.contains(['/', '\0']) || name == "." || name == ".." {
        return Err(invalid());
    }
    Ok(name.to_owned())
}
