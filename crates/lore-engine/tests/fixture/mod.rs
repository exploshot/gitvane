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

    fn entry(&mut self, hash: Hash, flags: u32, payload: &[u8], content: usize) {
        let group = format!(".lore/immutable/index/{:02x}", hash[0]);
        let pack = self.root().join(&group).join("1");
        let mut packed = if pack.exists() { std::fs::read(&pack).unwrap() } else { Vec::new() };
        let offset = u32::try_from(packed.len()).unwrap();
        packed.extend_from_slice(payload);
        self.write(&format!("{group}/1"), &packed);

        let mut entry = hash.to_vec();
        entry.extend([0; 16]);
        entry.extend(PARTITION);
        entry.extend(words(&[flags, u32::try_from(payload.len()).unwrap()]));
        entry.extend((content as u64).to_le_bytes());
        entry.extend(words(&[offset, 1, 0, 0]));
        let entries = self.buckets.entry((hash[0], hash[1])).or_default();
        entries.push(entry);
        let bytes = bucket(5, entries);
        self.write(&format!("{group}/index_{:02x}", hash[1]), &bytes);
    }

    fn store(&mut self, content: &[u8]) -> Hash {
        if content.len() <= FRAGMENT_BYTES {
            let hash = *blake3::hash(content).as_bytes();
            self.entry(hash, 0, content, content.len());
            return hash;
        }
        let mut list = Vec::new();
        for (index, chunk) in content.chunks(FRAGMENT_BYTES).enumerate() {
            list.extend(self.store(chunk));
            list.extend(((index * FRAGMENT_BYTES) as u64).to_le_bytes());
        }
        let hash = *blake3::hash(&list).as_bytes();
        self.entry(hash, 1, &list, content.len());
        hash
    }

    fn tree(&mut self, files: &[(&str, &[u8])]) -> Hash {
        let mut names = Vec::new();
        let mut block = vec![0_u8; 128 + 512 * 96];
        block[20..24].copy_from_slice(&words(&[1]));
        block[136..140].copy_from_slice(&words(&[1]));
        for (index, (name, content)) in files.iter().enumerate() {
            let id = u32::try_from(index).unwrap() + 1;
            let sibling = if index + 1 < files.len() { id + 1 } else { 0 };
            let start = 128 + id as usize * 96;
            let address = self.store(content);
            let offsets =
                words(&[u32::try_from(names.len()).unwrap(), u32::try_from(name.len()).unwrap()]);
            let file_id = blake3::hash(name.as_bytes());
            block[start..start + 2].copy_from_slice(&1_u16.to_le_bytes());
            block[start + 16..start + 20].copy_from_slice(&words(&[sibling]));
            block[start + 20..start + 28].copy_from_slice(&offsets);
            block[start + 48..start + 80].copy_from_slice(&address);
            block[start + 80..start + 96].copy_from_slice(&file_id.as_bytes()[..16]);
            names.extend_from_slice(name.as_bytes());
        }
        let names = self.store(&names);
        block[32..64].copy_from_slice(&names);
        let block = self.store(&block);
        let addresses = self.store(&block);
        let mut tree = words(&[0x3C71_BF05, 1, 0, 1, 0, 0, 0, 0]);
        tree.resize(288, 0);
        tree[64..96].copy_from_slice(&addresses);
        self.store(&tree)
    }

    pub fn revision(&mut self, number: u64, parent: Hash, files: &[(&str, &[u8])]) -> Hash {
        let message = format!("revision {number}");
        let length = u32::try_from(message.len()).unwrap();
        let mut metadata = words(&[0x6D65_7461, 1, 7, length, 6]);
        metadata.extend_from_slice(b"message");
        metadata.extend_from_slice(message.as_bytes());
        let metadata = self.store(&metadata);
        let tree = self.tree(files);
        let mut state = words(&[0xD37A_208E, 2, 0, 0, 0, 0]);
        state.extend(number.to_le_bytes());
        state.resize(320, 0);
        state[32..64].copy_from_slice(&parent);
        state[96..128].copy_from_slice(&tree);
        state[128..160].copy_from_slice(&metadata);
        self.store(&state)
    }

    pub fn commit(&mut self, revision: &Hash) {
        let digits: String = INSTANCE.iter().map(|byte| format!("{byte:02x}")).collect();
        let mut key = *blake3::hash(format!("urcanchor-current{digits}").as_bytes()).as_bytes();
        key[2] = 0;
        let mut entry = PARTITION.to_vec();
        entry.extend(key);
        entry.extend(revision);
        let path = format!(".lore/mutable/index/{:02x}/index_{:02x}", key[0], key[1]);
        self.write(&path, &bucket(3, &[entry]));
    }
}
