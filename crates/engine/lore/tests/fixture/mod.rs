use std::collections::BTreeMap;
use std::path::Path;

const PARTITION: [u8; 16] = [1; 16];
const INSTANCE: [u8; 16] = [2; 16];
const FRAGMENT_BYTES: usize = 1024;

type Hash = [u8; 32];

pub struct Fixture {
    directory: tempfile::TempDir,
    buckets: BTreeMap<(u8, u8), Vec<Vec<u8>>>,
}

#[derive(Clone, Default)]
pub struct Node {
    pub file: bool,
    pub link: bool,
    pub child: u32,
    pub sibling: u32,
    pub name: [u32; 2],
    pub content: Hash,
    pub id: [u8; 16],
}

pub fn bucket_path(hash: &Hash) -> String {
    format!(".lore/immutable/index/{:02x}/index_{:02x}", hash[0], hash[1])
}

fn words(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|value| value.to_le_bytes()).collect()
}

fn bucket(version: u32, entries: &[Vec<u8>]) -> Vec<u8> {
    let count = u32::try_from(entries.len()).unwrap();
    let mut bytes = words(&[version, 0, count, 0]);
    bytes.extend(words(&(0..count).collect::<Vec<_>>()));
    bytes.extend(entries.concat());
    bytes
}

impl Fixture {
    pub fn new() -> Self {
        let fixture = Self { directory: tempfile::tempdir().unwrap(), buckets: BTreeMap::new() };
        fixture.write(".lore/id", &PARTITION);
        fixture.write(".lore/instance", &INSTANCE);
        fixture.write(".lore/immutable/version", &words(&[5]));
        fixture.write(".lore/mutable/version", &words(&[3]));
        fixture
    }

    pub fn root(&self) -> &Path {
        self.directory.path()
    }

    pub fn write(&self, path: &str, bytes: &[u8]) {
        let path = self.root().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    pub fn entry(&mut self, hash: Hash, flags: u32, payload: &[u8], content: usize) {
        let known = self.buckets.entry((hash[0], hash[1])).or_default();
        if known.iter().any(|entry| entry.starts_with(&hash)) {
            return;
        }
        let path = format!(".lore/immutable/index/{:02x}/pack/1", hash[0]);
        let pack = self.root().join(&path);
        let mut packed = if pack.exists() { std::fs::read(&pack).unwrap() } else { Vec::new() };
        let offset = u32::try_from(packed.len()).unwrap();
        packed.extend_from_slice(payload);
        self.write(&path, &packed);

        let mut entry = hash.to_vec();
        entry.extend([0; 16]);
        entry.extend(PARTITION);
        entry.extend(words(&[flags, u32::try_from(payload.len()).unwrap()]));
        entry.extend((content as u64).to_le_bytes());
        entry.extend(words(&[offset, 1, 0, 0]));
        let entries = self.buckets.entry((hash[0], hash[1])).or_default();
        entries.push(entry);
        let bytes = bucket(5, entries);
        self.write(&bucket_path(&hash), &bytes);
    }

    pub fn list(&mut self, parts: &[(Hash, usize)], size: usize) -> Hash {
        let list: Vec<u8> = parts
            .iter()
            .flat_map(|(hash, start)| [hash.as_slice(), &(*start as u64).to_le_bytes()].concat())
            .collect();
        let hash = *blake3::hash(&list).as_bytes();
        self.entry(hash, 1, &list, size);
        hash
    }

    pub fn store(&mut self, content: &[u8]) -> Hash {
        if content.len() <= FRAGMENT_BYTES {
            let hash = *blake3::hash(content).as_bytes();
            self.entry(hash, 0, content, content.len());
            return hash;
        }
        let parts: Vec<_> = content
            .chunks(FRAGMENT_BYTES)
            .enumerate()
            .map(|(index, chunk)| (self.store(chunk), index * FRAGMENT_BYTES))
            .collect();
        self.list(&parts, content.len())
    }

    pub fn block(&mut self, nodes: &[Node], names: &Hash) -> Hash {
        let mut block = vec![0_u8; 128 + 512 * 96];
        block[20..24].copy_from_slice(&words(&[1]));
        block[32..64].copy_from_slice(names);
        for (slot, node) in nodes.iter().enumerate() {
            let start = 128 + slot * 96;
            let flags = u16::from(node.file) | (u16::from(node.link) << 1);
            block[start..start + 2].copy_from_slice(&flags.to_le_bytes());
            block[start + 8..start + 12].copy_from_slice(&words(&[node.child]));
            block[start + 16..start + 20].copy_from_slice(&words(&[node.sibling]));
            block[start + 20..start + 28].copy_from_slice(&words(&node.name));
            block[start + 48..start + 80].copy_from_slice(&node.content);
            block[start + 80..start + 96].copy_from_slice(&node.id);
        }
        self.store(&block)
    }

    pub fn tree_of(&mut self, blocks: &[Hash]) -> Hash {
        let addresses = self.store(&blocks.concat());
        let count = u32::try_from(blocks.len()).unwrap();
        let mut tree = words(&[0x3C71_BF05, 1, 0, count, 0, 0, 0, 0]);
        tree.resize(288, 0);
        tree[64..96].copy_from_slice(&addresses);
        self.store(&tree)
    }

    pub fn tree(&mut self, files: &[(&str, Hash)]) -> Hash {
        let mut names = Vec::new();
        let mut nodes = vec![Node { child: 1, ..Node::default() }];
        for (index, (name, content)) in files.iter().enumerate() {
            let next = u32::try_from(index).unwrap() + 2;
            let offset = u32::try_from(names.len()).unwrap();
            nodes.push(Node {
                file: true,
                sibling: if index + 1 < files.len() { next } else { 0 },
                name: [offset, u32::try_from(name.len()).unwrap()],
                content: *content,
                id: blake3::hash(name.as_bytes()).as_bytes()[..16].try_into().unwrap(),
                ..Node::default()
            });
            names.extend_from_slice(name.as_bytes());
        }
        let names = self.store(&names);
        let block = self.block(&nodes, &names);
        self.tree_of(&[block])
    }

    pub fn metadata(&mut self, message: &[u8]) -> Hash {
        let length = u32::try_from(message.len()).unwrap();
        let mut metadata = words(&[0x6D65_7461, 1, 7, length, 6]);
        metadata.extend_from_slice(b"message");
        metadata.extend_from_slice(message);
        self.store(&metadata)
    }

    pub fn state(&mut self, number: u64, parent: Hash, tree: Hash, metadata: Hash) -> Hash {
        self.merged(number, [parent, [0; 32]], tree, metadata)
    }

    pub fn merged(&mut self, number: u64, parents: [Hash; 2], tree: Hash, metadata: Hash) -> Hash {
        let mut state = words(&[0xD37A_208E, 2, 0, 0, 0, 0]);
        state.extend(number.to_le_bytes());
        state.resize(320, 0);
        state[32..96].copy_from_slice(&parents.concat());
        state[96..128].copy_from_slice(&tree);
        state[128..160].copy_from_slice(&metadata);
        self.store(&state)
    }

    pub fn revision(&mut self, number: u64, parent: Hash, files: &[(&str, &[u8])]) -> Hash {
        let metadata = self.metadata(format!("revision {number}").as_bytes());
        let files: Vec<_> =
            files.iter().map(|(name, content)| (*name, self.store(content))).collect();
        let tree = self.tree(&files);
        self.state(number, parent, tree, metadata)
    }

    pub fn commit(&mut self, revision: &Hash) {
        self.anchor("anchor-current", revision);
    }

    pub fn anchor(&mut self, name: &str, revision: &Hash) {
        let digits: String = INSTANCE.iter().map(|byte| format!("{byte:02x}")).collect();
        let mut key = *blake3::hash(format!("urc{name}{digits}").as_bytes()).as_bytes();
        key[2] = 0;
        let mut entry = PARTITION.to_vec();
        entry.extend(key);
        entry.extend(revision);
        let path = format!(".lore/mutable/index/{:02x}/index_{:02x}", key[0], key[1]);
        self.write(&path, &bucket(3, &[entry]));
    }
}
