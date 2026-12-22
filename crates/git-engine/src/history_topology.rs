use std::cmp::Ordering;
use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::SystemTime;

use git2::{ObjectFormat, ObjectType, Oid, Repository};
use shared_errors::Error;

use crate::repository::git_err;
use crate::validation::{is_absent, is_canonical_oid_hex};

const OPERATION: &str = "history_topology";
pub(crate) const UNRANKED: u32 = u32::MAX;
const GRAFTS_FILE: &str = "info/grafts";
const SHALLOW_FILE: &str = "shallow";
const REPLACE_REFS_GLOB: &str = "refs/replace/*";
const REPLACE_REFS_PREFIX: &str = "refs/replace/";
const NO_REPLACE_OBJECTS_ENV: &str = "GIT_NO_REPLACE_OBJECTS";
const USE_REPLACE_REFS_KEY: &str = "core.useReplaceRefs";
const MAX_REPLACE_CHAIN_DEPTH: usize = 5;
const REPLACE_CHAIN_TOO_DEEP: &str = "replace ref chain exceeds the maximum depth";
const REPLACE_REF_UNRESOLVED: &str = "replace ref did not resolve to an object id";
const INFO_DIRECTORY: &str = "objects/info";
const GRAPH_FILE: &str = "commit-graph";
const CHAIN_DIRECTORY: &str = "commit-graphs";
const CHAIN_FILE: &str = "commit-graph-chain";
const MAX_GRAPH_BYTES: u64 = 256 * 1024 * 1024;
const MAX_GRAPH_LAYERS: usize = 64;
const MAX_GRAPH_PARENTS: usize = 65_536;
const MAX_CACHED_GRAPHS: usize = 8;
const CACHE_UNAVAILABLE: &str = "commit-graph cache is unavailable";
const SIGNATURE: &[u8] = b"CGPH\x01\x01";
const HEADER_BYTES: usize = 8;
const CHUNK_ENTRY_BYTES: usize = 12;
const CHUNK_NAME_BYTES: usize = 4;
const WORD_BYTES: usize = 4;
const FANOUT_LAST: usize = 255;
const OID_BYTES: usize = 20;
const ENTRY_BYTES: usize = 36;
const NO_PARENT: u32 = 0x7000_0000;
const EDGE_FLAG: u32 = 0x8000_0000;
const TIME_HIGH_BITS: u32 = 2;
const TIME_HIGH_MASK: u32 = 3;

pub(crate) struct Topology {
    pub(crate) timestamp: i64,
    pub(crate) generation: u32,
    pub(crate) parents: Vec<Oid>,
}

impl Topology {
    pub(crate) fn load(
        repo: &Repository,
        graph: Option<&CommitGraphFile>,
        replace: &ReplaceMap,
        oid: Oid,
    ) -> Result<Self, git2::Error> {
        if let Some(entry) = graph.and_then(|graph| graph.commit(oid)) {
            return Ok(entry);
        }
        let commit = repo.find_commit(replace.resolve(oid))?;
        Ok(Self {
            timestamp: commit.time().seconds(),
            generation: UNRANKED,
            parents: commit.parent_ids().collect(),
        })
    }
}

pub(crate) struct ReplaceMap(HashMap<Oid, Oid>);

impl ReplaceMap {
    pub(crate) fn empty() -> Self {
        Self(HashMap::new())
    }

    pub(crate) fn load(repo: &Repository) -> Result<Self, Error> {
        if !replace_refs_enabled(repo)? {
            return Ok(Self::empty());
        }
        let mut map = HashMap::new();
        let references =
            repo.references_glob(REPLACE_REFS_GLOB).map_err(|error| git_err(OPERATION, error))?;
        for reference in references {
            let reference = reference.map_err(|error| git_err(OPERATION, error))?;
            let name = reference.name().map_err(|error| git_err(OPERATION, error))?;
            let Some(hex) = name.strip_prefix(REPLACE_REFS_PREFIX) else { continue };
            let original = match Oid::from_str_ext(hex, repo.object_format()) {
                Ok(original) => original,
                Err(_) => {
                    tracing::warn!(replace_ref = name, "bad replace ref name");
                    continue;
                }
            };
            let target = match reference.target() {
                Some(target) => target,
                None => {
                    let resolved =
                        reference.resolve().map_err(|error| git_err(OPERATION, error))?;
                    resolved.target().ok_or_else(|| invalid(REPLACE_REF_UNRESOLVED))?
                }
            };
            map.insert(original, target);
        }
        for &start in map.keys() {
            let mut current = start;
            for _ in 0..MAX_REPLACE_CHAIN_DEPTH {
                match map.get(&current) {
                    Some(next) => current = *next,
                    None => break,
                }
            }
            if map.contains_key(&current) {
                return Err(invalid(REPLACE_CHAIN_TOO_DEEP));
            }
        }
        Ok(Self(map))
    }

    pub(crate) fn resolve(&self, oid: Oid) -> Oid {
        let mut current = oid;
        while let Some(next) = self.0.get(&current) {
            current = *next;
        }
        current
    }
}

fn replace_refs_enabled(repo: &Repository) -> Result<bool, Error> {
    if std::env::var_os(NO_REPLACE_OBJECTS_ENV).is_some() {
        return Ok(false);
    }
    let config = crate::git_environment::readable_repo_config(repo, OPERATION)?;
    match crate::git_environment::optional_config(config.get_bool(USE_REPLACE_REFS_KEY), OPERATION)?
    {
        Some(enabled) => Ok(enabled),
        None => Ok(true),
    }
}

pub(crate) struct CommitGraphFile {
    layers: Vec<Layer>,
}

type FileStamp = (PathBuf, SystemTime, u64);

struct CachedGraph {
    common: PathBuf,
    signature: Vec<FileStamp>,
    graph: Arc<CommitGraphFile>,
}

static GRAPH_CACHE: OnceLock<Mutex<VecDeque<CachedGraph>>> = OnceLock::new();

pub(crate) fn has_replace_refs(repo: &Repository) -> Result<bool, Error> {
    if !replace_refs_enabled(repo)? {
        return Ok(false);
    }
    Ok(repo
        .references_glob(REPLACE_REFS_GLOB)
        .map_err(|error| git_err(OPERATION, error))?
        .next()
        .is_some())
}

fn stamp(path: &Path) -> Result<Option<FileStamp>, Error> {
    match std::fs::metadata(path) {
        Ok(metadata) if metadata.is_file() && metadata.len() <= MAX_GRAPH_BYTES => {
            let modified = metadata.modified().map_err(fault)?;
            Ok(Some((path.to_path_buf(), modified, metadata.len())))
        }
        Ok(_) => Ok(None),
        Err(error) if is_absent(&error) => Ok(None),
        Err(error) => Err(fault(error)),
    }
}

impl CommitGraphFile {
    pub(crate) fn open(repo: &Repository) -> Result<Option<Arc<Self>>, Error> {
        let common = repo.commondir().to_path_buf();
        if repo.object_format() != ObjectFormat::Sha1
            || std::fs::exists(common.join(GRAFTS_FILE)).map_err(fault)?
            || std::fs::exists(common.join(SHALLOW_FILE)).map_err(fault)?
            || has_replace_refs(repo)?
        {
            return Ok(None);
        }
        let info = common.join(INFO_DIRECTORY);
        if let Some(single) = stamp(&info.join(GRAPH_FILE))? {
            let path = single.0.clone();
            return Self::cached(common, vec![single], move || {
                let Some(bytes) = read_graph_file(&path)? else { return Ok(None) };
                Ok(Self::layered(vec![bytes]))
            });
        }
        let directory = info.join(CHAIN_DIRECTORY);
        let Some(chain_stamp) = stamp(&directory.join(CHAIN_FILE))? else { return Ok(None) };
        let Some(chain_bytes) = read_graph_file(&chain_stamp.0)? else { return Ok(None) };
        let chain = String::from_utf8_lossy(&chain_bytes);
        if chain.lines().count() > MAX_GRAPH_LAYERS || !chain.lines().all(is_canonical_oid_hex) {
            return Ok(None);
        }
        let mut signature = vec![chain_stamp];
        for name in chain.lines() {
            let Some(layer_stamp) = stamp(&directory.join(format!("graph-{name}.graph")))? else {
                return Ok(None);
            };
            signature.push(layer_stamp);
        }
        let paths = signature[1..].iter().map(|entry| entry.0.clone()).collect::<Vec<_>>();
        Self::cached(common, signature, move || {
            let mut files = Vec::with_capacity(paths.len());
            for path in &paths {
                let Some(bytes) = read_graph_file(path)? else { return Ok(None) };
                files.push(bytes);
            }
            Ok(Self::layered(files))
        })
    }

    fn cached(
        common: PathBuf,
        signature: Vec<FileStamp>,
        build: impl FnOnce() -> Result<Option<Self>, Error>,
    ) -> Result<Option<Arc<Self>>, Error> {
        let cache = GRAPH_CACHE.get_or_init(|| Mutex::new(VecDeque::new()));
        {
            let entries = cache.lock().map_err(|_| cache_unavailable())?;
            if let Some(entry) =
                entries.iter().find(|entry| entry.common == common && entry.signature == signature)
            {
                return Ok(Some(Arc::clone(&entry.graph)));
            }
        }
        let Some(graph) = build()? else { return Ok(None) };
        let graph = Arc::new(graph);
        let mut entries = cache.lock().map_err(|_| cache_unavailable())?;
        entries.retain(|entry| entry.common != common);
        if entries.len() == MAX_CACHED_GRAPHS {
            entries.pop_front();
        }
        entries.push_back(CachedGraph { common, signature, graph: Arc::clone(&graph) });
        Ok(Some(graph))
    }

    fn layered(files: Vec<Vec<u8>>) -> Option<Self> {
        let mut layers = Vec::with_capacity(files.len());
        let mut base = 0;
        for bytes in files {
            let layer = Layer::parse(bytes, base, layers.len())?;
            base += layer.count;
            layers.push(layer);
        }
        Some(Self { layers })
    }

    fn commit(&self, oid: Oid) -> Option<Topology> {
        let (layer, index) =
            self.layers.iter().find_map(|layer| Some((layer, layer.find(oid.as_bytes())?)))?;
        let entry = section(&layer.bytes, layer.commits, index, ENTRY_BYTES)?;
        let words = section(entry, OID_BYTES, 0, ENTRY_BYTES - OID_BYTES)?;
        let (first, second, packed) = (word(words, 0, 0)?, word(words, 0, 1)?, word(words, 0, 2)?);
        let mut parents = Vec::new();
        if first != NO_PARENT {
            parents.push(self.oid(first)?);
        }
        if second & EDGE_FLAG != 0 {
            let edges = layer.edges?;
            let start = (second & !EDGE_FLAG) as usize;
            let mut last = false;
            for position in (start..).take(MAX_GRAPH_PARENTS) {
                let edge = word(&layer.bytes, edges, position)?;
                parents.push(self.oid(edge & !EDGE_FLAG)?);
                last = edge & EDGE_FLAG != 0;
                if last {
                    break;
                }
            }
            if !last {
                return None;
            }
        } else if second != NO_PARENT {
            parents.push(self.oid(second)?);
        }
        let generation = packed >> TIME_HIGH_BITS;
        let high = i64::from(packed & TIME_HIGH_MASK) << u32::BITS;
        let timestamp = high | i64::from(word(words, 0, 3)?);
        (generation > 0).then_some(Topology { timestamp, generation, parents })
    }

    fn oid(&self, position: u32) -> Option<Oid> {
        let position = position as usize;
        let layer = self.layers.iter().rfind(|layer| layer.base <= position)?;
        Oid::from_bytes(layer.oid(position - layer.base)?).ok()
    }
}

struct Layer {
    bytes: Vec<u8>,
    base: usize,
    count: usize,
    fanout: usize,
    oids: usize,
    commits: usize,
    edges: Option<usize>,
}

impl Layer {
    fn parse(bytes: Vec<u8>, base: usize, depth: usize) -> Option<Self> {
        let header = section(&bytes, 0, 0, HEADER_BYTES)?;
        let &[chunks, below] = header.strip_prefix(SIGNATURE)? else { return None };
        if usize::from(below) != depth {
            return None;
        }
        let mut starts = HashMap::new();
        for index in 0..usize::from(chunks) {
            let entry = section(&bytes, HEADER_BYTES, index, CHUNK_ENTRY_BYTES)?;
            let (name, offset) = entry.split_at_checked(CHUNK_NAME_BYTES)?;
            let offset = u64::from_be_bytes(offset.try_into().ok()?);
            starts.insert(name.to_vec(), usize::try_from(offset).ok()?);
        }
        let start = |name: &[u8]| starts.get(name).copied();
        let (fanout, oids, commits) = (start(b"OIDF")?, start(b"OIDL")?, start(b"CDAT")?);
        let edges = start(b"EDGE");
        let count = word(&bytes, fanout, FANOUT_LAST)? as usize;
        Some(Self { bytes, base, count, fanout, oids, commits, edges })
    }

    fn oid(&self, index: usize) -> Option<&[u8]> {
        if index >= self.count {
            return None;
        }
        section(&self.bytes, self.oids, index, OID_BYTES)
    }

    fn find(&self, oid: &[u8]) -> Option<usize> {
        let first = usize::from(*oid.first()?);
        let mut low = match first.checked_sub(1) {
            Some(previous) => word(&self.bytes, self.fanout, previous)? as usize,
            None => 0,
        };
        let mut high = word(&self.bytes, self.fanout, first)? as usize;
        while low < high {
            let middle = low + (high - low) / 2;
            match self.oid(middle)?.cmp(oid) {
                Ordering::Less => low = middle + 1,
                Ordering::Greater => high = middle,
                Ordering::Equal => return Some(middle),
            }
        }
        None
    }
}

fn section(bytes: &[u8], start: usize, index: usize, size: usize) -> Option<&[u8]> {
    let from = index.checked_mul(size)?.checked_add(start)?;
    bytes.get(from..from.checked_add(size)?)
}

fn word(bytes: &[u8], start: usize, index: usize) -> Option<u32> {
    section(bytes, start, index, WORD_BYTES)?.try_into().ok().map(u32::from_be_bytes)
}

fn read_graph_file(path: &Path) -> Result<Option<Vec<u8>>, Error> {
    match std::fs::metadata(path) {
        Ok(metadata) if metadata.is_file() && metadata.len() <= MAX_GRAPH_BYTES => {}
        Ok(_) => return Ok(None),
        Err(error) if is_absent(&error) => return Ok(None),
        Err(error) => return Err(fault(error)),
    }
    let mut bytes = Vec::new();
    match File::open(path).and_then(|file| file.take(MAX_GRAPH_BYTES).read_to_end(&mut bytes)) {
        Ok(_) => Ok(Some(bytes)),
        Err(error) if is_absent(&error) => Ok(None),
        Err(error) => Err(fault(error)),
    }
}

fn invalid(reason: &str) -> Error {
    Error::Validation { reason: reason.to_owned() }
}

fn fault(error: impl std::fmt::Display) -> Error {
    Error::Git { operation: OPERATION, detail: error.to_string() }
}

fn cache_unavailable() -> Error {
    Error::Git { operation: OPERATION, detail: CACHE_UNAVAILABLE.to_owned() }
}

pub(super) fn read<C>(
    repo: &Repository,
    graph: &CommitGraphFile,
    tips: &[Oid],
    checkpoint: &mut C,
) -> Result<HashMap<Oid, Topology>, Error>
where
    C: FnMut() -> Result<(), Error>,
{
    let mut topology = HashMap::new();
    let mut pending = tips.to_vec();
    while let Some(oid) = pending.pop() {
        if topology.contains_key(&oid) {
            continue;
        }
        checkpoint()?;
        let entry = Topology::load(repo, Some(graph), &ReplaceMap::empty(), oid)
            .map_err(|error| git_err(OPERATION, error))?;
        pending.extend(&entry.parents);
        topology.insert(oid, entry);
    }
    Ok(topology)
}

pub(super) fn parent_fingerprint(parents: &[Oid]) -> Result<Oid, Error> {
    let mut bytes = Vec::with_capacity(parents.len() * OID_BYTES);
    for parent in parents {
        bytes.extend_from_slice(parent.as_bytes());
    }
    Oid::hash_object(ObjectType::Blob, &bytes).map_err(fault)
}

pub(super) fn validate_object(
    id: Oid,
    bytes: &[u8],
    timestamp: i64,
    parents: &[Oid],
    expected_time: Option<i64>,
    expected_parents: Oid,
) -> Result<(), Error> {
    if parent_fingerprint(parents)? != expected_parents
        || expected_time != Some(timestamp)
        || Oid::hash_object_ext(ObjectType::Commit, bytes, id.object_format()).map_err(fault)? != id
    {
        return Err(invalid("history cached topology does not match commit object"));
    }
    Ok(())
}

#[cfg(test)]
#[path = "../tests/unit/history_topology.rs"]
mod tests;
