use super::*;

const PORTABLE_CURSOR_VERSION: &[u8] = b"gv-log-v3";
const STREAMED_LOG_CURSOR_VERSION: &[u8] = b"gv-log-v17";
const STREAMED_CURSOR_KEY_READ_LIMIT: usize = STREAMED_CURSOR_KEY_BYTES + 1;
const MAX_STREAMED_CURSOR_PAYLOAD_BYTES: usize =
    (MAX_STREAMED_LOG_CURSOR_BYTES - STREAMED_CURSOR_FIXED_BYTES) / 2;
const SHA256_BLOCK_BYTES: usize = 64;
const HMAC_INNER_PAD: u8 = 0x36;
const HMAC_OUTER_PAD: u8 = 0x5c;
#[cfg(unix)]
const PRIVATE_FILE_MODE: u32 = 0o600;
const STREAMED_CURSOR_KEY_FILE: &str = "gitvane-log-cursor-key";
const STREAMED_CURSOR_STATE_DIR: &str = "gitvane-log-cursor-state";
const STREAMED_CURSOR_STATE_NAME_BYTES: usize = STREAMED_CURSOR_KEY_BYTES * 2;
#[cfg(unix)]
const PRIVATE_DIR_MODE: u32 = 0o700;

pub(super) fn token_hash(secret: &RandomState, value: u64) -> u64 {
    secret.hash_one(value)
}

pub(super) fn position_token(secret: &RandomState, index: usize) -> String {
    format!("{index:016x}-{:016x}", token_hash(secret, index as u64))
}

pub(super) fn portable_snapshot_id(session: &GraphPageSession) -> Result<String, Error> {
    let mut hasher = Sha256::new();
    hash_field(&mut hasher, PORTABLE_CURSOR_VERSION);
    hash_field(&mut hasher, session.snapshot.repository_id().as_bytes());
    let filter = serde_json::to_vec(&session.snapshot.seed_filter())
        .map_err(|error| invalid(&format!("graph filter serialization failed: {error}")))?;
    hash_field(&mut hasher, &filter);
    let selection = serde_json::to_vec(&(
        &session.filter,
        &session.positive_refs,
        session.log_exclusions,
        session.log_graph,
        &session.log_filter,
    ))
    .map_err(|error| invalid(&format!("graph selection serialization failed: {error}")))?;
    hash_field(&mut hasher, &selection);
    let pinned = serde_json::to_vec(&session.pinned_sha)
        .map_err(|error| invalid(&format!("graph pin serialization failed: {error}")))?;
    hash_field(&mut hasher, &pinned);
    hash_field(&mut hasher, &(session.snapshot.tips().len() as u64).to_be_bytes());
    for tip in session.snapshot.tips() {
        hash_field(&mut hasher, tip.name().as_bytes());
        hash_field(&mut hasher, tip.target_oid().as_bytes());
    }
    let head = serde_json::to_vec(&session.snapshot.head_ref_name())
        .map_err(|error| invalid(&format!("graph head serialization failed: {error}")))?;
    hash_field(&mut hasher, &head);
    let mut shallow: Vec<_> = session.snapshot.shallow_boundaries().collect();
    shallow.sort_unstable();
    hash_field(&mut hasher, &(shallow.len() as u64).to_be_bytes());
    for boundary in shallow {
        hash_field(&mut hasher, boundary.as_bytes());
    }
    hash_field(&mut hasher, &(session.nodes.len() as u64).to_be_bytes());
    for node in &session.nodes {
        hash_field(&mut hasher, node.sha.as_bytes());
    }
    let digest = hasher.finalize();
    Ok(digest[..SNAPSHOT_TOKEN_LENGTH / 2].iter().map(|byte| format!("{byte:02x}")).collect())
}

pub(super) fn streamed_log_snapshot_id(
    snapshot: &CommitGraphRefSnapshot,
    seed_filter: Option<&GraphSeedFilter>,
    positive_refs: &[String],
    filter: &LogFilter,
    graph: bool,
) -> Result<String, Error> {
    let mut hasher = Sha256::new();
    hash_field(&mut hasher, STREAMED_LOG_CURSOR_VERSION);
    hash_field(&mut hasher, snapshot.repository_id().as_bytes());
    let selection = serde_json::to_vec(&(seed_filter, positive_refs, filter, graph))
        .map_err(|error| invalid(&format!("log selection serialization failed: {error}")))?;
    hash_field(&mut hasher, &selection);
    hash_field(&mut hasher, &(snapshot.tips().len() as u64).to_be_bytes());
    for tip in snapshot.tips() {
        hash_field(&mut hasher, tip.name().as_bytes());
        hash_field(&mut hasher, tip.target_oid().as_bytes());
    }
    let head = serde_json::to_vec(&snapshot.head_ref_name())
        .map_err(|error| invalid(&format!("graph head serialization failed: {error}")))?;
    hash_field(&mut hasher, &head);
    let mut shallow: Vec<_> = snapshot.shallow_boundaries().collect();
    shallow.sort_unstable();
    hash_field(&mut hasher, &(shallow.len() as u64).to_be_bytes());
    for boundary in shallow {
        hash_field(&mut hasher, boundary.as_bytes());
    }
    let digest = hasher.finalize();
    Ok(digest[..SNAPSHOT_TOKEN_LENGTH / 2].iter().map(|byte| format!("{byte:02x}")).collect())
}

pub(super) fn portable_position_token(
    id: &str,
    index: usize,
    key: &[u8; STREAMED_CURSOR_KEY_BYTES],
) -> String {
    let unsigned = format!("{index:016x}");
    let checksum =
        position_checksum(PORTABLE_CURSOR_VERSION, id, &unsigned, key, STREAMED_CURSOR_MAC_BYTES);
    format!("{index:016x}-{checksum}")
}

pub(super) fn streamed_cursor_key(
    repo: &Repository,
) -> Result<[u8; STREAMED_CURSOR_KEY_BYTES], Error> {
    let path = repo.commondir().join(STREAMED_CURSOR_KEY_FILE);
    let mut key = [0; STREAMED_CURSOR_KEY_BYTES];
    match File::open(&path) {
        Ok(file) => key = read_streamed_cursor_key(file)?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            getrandom::fill(&mut key).map_err(git_log_failure)?;
            let mut builder = tempfile::Builder::new();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                builder.permissions(std::fs::Permissions::from_mode(PRIVATE_FILE_MODE));
            }
            let mut temporary = builder.tempfile_in(repo.commondir()).map_err(git_log_failure)?;
            temporary.write_all(&key).map_err(git_log_failure)?;
            temporary.as_file().sync_all().map_err(git_log_failure)?;
            match temporary.persist_noclobber(&path) {
                Ok(_) => {
                    File::open(repo.commondir())
                        .map_err(git_log_failure)?
                        .sync_all()
                        .map_err(git_log_failure)?;
                }
                Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => {
                    key = read_streamed_cursor_key(File::open(&path).map_err(git_log_failure)?)?;
                }
                Err(error) => return Err(git_log_failure(error.error)),
            }
        }
        Err(error) => return Err(git_log_failure(error)),
    }
    Ok(key)
}

fn read_streamed_cursor_key(file: File) -> Result<[u8; STREAMED_CURSOR_KEY_BYTES], Error> {
    let mut bytes = Vec::with_capacity(STREAMED_CURSOR_KEY_READ_LIMIT);
    file.take(STREAMED_CURSOR_KEY_READ_LIMIT as u64)
        .read_to_end(&mut bytes)
        .map_err(git_log_failure)?;
    let mut key = [0; STREAMED_CURSOR_KEY_BYTES];
    if bytes.len() != key.len() {
        return Err(invalid("log cursor key has an invalid length"));
    }
    key.copy_from_slice(&bytes);
    Ok(key)
}

fn streamed_cursor_state_name(id: &str, bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hash_field(&mut hasher, id.as_bytes());
    hash_field(&mut hasher, bytes);
    hasher.finalize().iter().map(|byte| format!("{byte:02x}")).collect()
}

fn streamed_cursor_state_dir(repo: &Repository) -> Result<std::path::PathBuf, Error> {
    let directory = repo.commondir().join(STREAMED_CURSOR_STATE_DIR);
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(PRIVATE_DIR_MODE);
    }
    match builder.create(&directory) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(git_log_failure(error)),
    }
    let metadata = fs::symlink_metadata(&directory).map_err(git_log_failure)?;
    if !metadata.file_type().is_dir() || metadata.file_type().is_symlink() {
        return Err(invalid("log cursor state directory is invalid"));
    }
    Ok(directory)
}

fn prune_streamed_cursor_states(directory: &Path, incoming_bytes: usize) -> Result<(), Error> {
    if incoming_bytes > MAX_STORE_BYTES {
        return Err(invalid("log cursor state exceeds the store byte budget"));
    }
    let now = SystemTime::now();
    let mut entries = Vec::new();
    let mut total = incoming_bytes as u64;
    for item in fs::read_dir(directory).map_err(git_log_failure)? {
        let item = item.map_err(git_log_failure)?;
        let name = item.file_name();
        let Some(name) = name.to_str() else { continue };
        if name.len() != STREAMED_CURSOR_STATE_NAME_BYTES
            || !name.bytes().all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
            || !item.file_type().map_err(git_log_failure)?.is_file()
        {
            continue;
        }
        let metadata = item.metadata().map_err(git_log_failure)?;
        let modified = metadata.modified().map_err(git_log_failure)?;
        if now.duration_since(modified).is_ok_and(|age| age >= MAX_AGE) {
            fs::remove_file(item.path()).map_err(git_log_failure)?;
            continue;
        }
        total = total
            .checked_add(metadata.len())
            .ok_or_else(|| invalid("log cursor store byte count overflow"))?;
        entries.push((modified, item.path(), metadata.len()));
    }
    entries.sort_unstable_by_key(|(modified, _, _)| *modified);
    for (_, path, bytes) in entries {
        if total <= MAX_STORE_BYTES as u64 {
            break;
        }
        fs::remove_file(path).map_err(git_log_failure)?;
        total -= bytes;
    }
    Ok(())
}

fn store_streamed_cursor_state(repo: &Repository, id: &str, bytes: &[u8]) -> Result<String, Error> {
    if bytes.len() > MAX_SESSION_BYTES {
        return Err(invalid("log cursor state exceeds the session byte budget"));
    }
    let directory = streamed_cursor_state_dir(repo)?;
    prune_streamed_cursor_states(&directory, bytes.len())?;
    let name = streamed_cursor_state_name(id, bytes);
    let path = directory.join(&name);
    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(PRIVATE_FILE_MODE));
    }
    let mut temporary = builder.tempfile_in(&directory).map_err(git_log_failure)?;
    temporary.write_all(bytes).map_err(git_log_failure)?;
    temporary.as_file().sync_all().map_err(git_log_failure)?;
    match temporary.persist_noclobber(&path) {
        Ok(_) => {
            File::open(&directory).map_err(git_log_failure)?.sync_all().map_err(git_log_failure)?
        }
        Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(git_log_failure(error.error)),
    }
    Ok(name)
}

fn load_streamed_cursor_state(
    repo: &Repository,
    id: &str,
    name: &str,
    cursor: &GraphCursor,
) -> Result<StreamedLogPosition, Error> {
    if name.len() != STREAMED_CURSOR_STATE_NAME_BYTES
        || !name.bytes().all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    {
        return Err(rejected(cursor, "malformed graph position"));
    }
    let directory = repo.commondir().join(STREAMED_CURSOR_STATE_DIR);
    let metadata = fs::symlink_metadata(&directory).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            expired(cursor)
        } else {
            rejected(cursor, "graph cursor state is unavailable")
        }
    })?;
    if !metadata.file_type().is_dir() || metadata.file_type().is_symlink() {
        return Err(rejected(cursor, "graph cursor state is unavailable"));
    }
    let file = File::open(directory.join(name)).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            expired(cursor)
        } else {
            rejected(cursor, "graph cursor state is unavailable")
        }
    })?;
    let modified = file.metadata().map_err(git_log_failure)?.modified().map_err(git_log_failure)?;
    if SystemTime::now().duration_since(modified).is_ok_and(|age| age >= MAX_AGE) {
        return Err(expired(cursor));
    }
    let mut bytes = Vec::new();
    file.take(MAX_SESSION_BYTES as u64 + 1).read_to_end(&mut bytes).map_err(git_log_failure)?;
    if bytes.len() > MAX_SESSION_BYTES || streamed_cursor_state_name(id, &bytes) != name {
        return Err(rejected(cursor, "graph cursor state is invalid"));
    }
    serde_json::from_slice(&bytes).map_err(|_| rejected(cursor, "graph cursor state is invalid"))
}

pub(super) fn encode_streamed_position(
    repo: &Repository,
    id: &str,
    state: &StreamedLogPosition,
    key: &[u8; STREAMED_CURSOR_KEY_BYTES],
    cursor_budget_bytes: usize,
) -> Result<String, Error> {
    let payload_budget = cursor_budget_bytes
        .min(MAX_STREAMED_LOG_CURSOR_BYTES)
        .checked_sub(STREAMED_CURSOR_FIXED_BYTES)
        .ok_or_else(|| invalid("log cursor exceeds the input bound"))?
        / 2;
    let mut state_bytes = serde_json::to_vec(state)
        .map_err(|error| invalid(&format!("log cursor serialization failed: {error}")))?;
    if state_bytes.len() > MAX_WALK_STATE_BYTES && state.walk.is_some() {
        let mut replay = state.clone();
        replay.walk = Some(ResumeWalk::Replay);
        let replay_bytes = serde_json::to_vec(&replay)
            .map_err(|error| invalid(&format!("log cursor serialization failed: {error}")))?;
        if replay_bytes.len() <= MAX_STREAMED_CURSOR_PAYLOAD_BYTES {
            state_bytes = replay_bytes;
        }
    }
    if state_bytes.len() > payload_budget {
        let state_file = store_streamed_cursor_state(repo, id, &state_bytes)?;
        state_bytes = serde_json::to_vec(&StreamedCursorReference { state_file })
            .map_err(|error| invalid(&format!("log cursor serialization failed: {error}")))?;
    }
    if state_bytes.len() > payload_budget {
        return Err(invalid("log cursor exceeds the input bound"));
    }
    let payload: String = state_bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    let unsigned = format!("{:016x}-{payload}", state.index);
    let checksum = streamed_position_checksum(id, &unsigned, key);
    Ok(format!("{unsigned}-{checksum}"))
}

pub(super) fn streamed_opening_rails(
    lanes: &[Option<String>],
    nodes: &[CommitNode],
    start: usize,
    count: usize,
) -> Vec<Option<usize>> {
    lanes
        .iter()
        .map(|occupant| {
            occupant.as_ref().map(|sha| {
                let relative = match nodes.iter().position(|node| node.sha.as_str() == sha.as_str())
                {
                    Some(row) => row,
                    None => count,
                };
                start + relative
            })
        })
        .collect()
}

pub(super) fn decode_streamed_position(
    repo: &Repository,
    cursor: &GraphCursor,
    id: &str,
    key: &[u8; STREAMED_CURSOR_KEY_BYTES],
) -> Result<StreamedLogPosition, Error> {
    if cursor.snapshot_id.len() != SNAPSHOT_TOKEN_LENGTH
        || !cursor
            .snapshot_id
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    {
        return Err(rejected(cursor, "malformed graph snapshot"));
    }
    if cursor.position.len() > MAX_STREAMED_LOG_CURSOR_BYTES {
        return Err(rejected(cursor, "graph position exceeds the input bound"));
    }
    let fields: Vec<_> = cursor.position.split(CURSOR_SEPARATOR).collect();
    if fields.len() != STREAMED_CURSOR_FIELDS
        || fields[0].len() != TOKEN_PART_LENGTH
        || fields[2].len() != STREAMED_CURSOR_MAC_BYTES * 2
    {
        return Err(rejected(cursor, "malformed graph position"));
    }
    let unsigned = format!("{}-{}", fields[0], fields[1]);
    let expected_checksum = streamed_position_checksum(id, &unsigned, key);
    if fields[2]
        .bytes()
        .zip(expected_checksum.bytes())
        .fold(0u8, |difference, (left, right)| difference | (left ^ right))
        != 0
    {
        return Err(rejected(cursor, "graph position is invalid for this snapshot"));
    }
    let bytes = fields[1].as_bytes();
    if !bytes.len().is_multiple_of(2) {
        return Err(rejected(cursor, "malformed graph position"));
    }
    let (pairs, _) = bytes.as_chunks::<2>();
    let payload = pairs
        .iter()
        .map(|pair| {
            let digits = std::str::from_utf8(pair.as_slice())
                .map_err(|_| rejected(cursor, "malformed graph position"))?;
            u8::from_str_radix(digits, 16).map_err(|_| rejected(cursor, "malformed graph position"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let state: StreamedLogPosition = match serde_json::from_slice(&payload) {
        Ok(state) => state,
        Err(_) => {
            let reference: StreamedCursorReference = serde_json::from_slice(&payload)
                .map_err(|_| rejected(cursor, "malformed graph position"))?;
            load_streamed_cursor_state(repo, id, &reference.state_file, cursor)?
        }
    };
    let index = usize::from_str_radix(fields[0], 16)
        .map_err(|_| rejected(cursor, "malformed graph position"))?;
    if state.index != index
        || index == 0
        || state.positive_refs.len() > MAX_SEED_TIPS
        || state
            .positive_refs
            .iter()
            .any(|oid| crate::validation::parse_repository_oid(repo, oid).is_err())
        || state.seed_filter.as_ref().is_some_and(|filter| {
            filter.solo_ref.is_some() || validate_log_hidden_refs(Some(filter)).is_err()
        })
        || state.lanes.len() > MAX_SEED_TIPS
        || !state.text_graph.is_well_formed(MAX_SEED_TIPS)
        || !state.medium_text_graph.is_well_formed(MAX_SEED_TIPS)
        || state.next_graph_commit.as_ref().is_some_and(|next| !next.is_well_formed())
        || state
            .lanes
            .iter()
            .flatten()
            .any(|oid| crate::validation::parse_repository_oid(repo, oid).is_err())
        || state.walk.as_ref().is_some_and(|walk| !walk.is_well_formed())
    {
        return Err(rejected(cursor, "graph position is invalid for this snapshot"));
    }
    Ok(state)
}

fn streamed_position_checksum(
    id: &str,
    unsigned: &str,
    key: &[u8; STREAMED_CURSOR_KEY_BYTES],
) -> String {
    position_checksum(STREAMED_LOG_CURSOR_VERSION, id, unsigned, key, STREAMED_CURSOR_MAC_BYTES)
}

fn position_checksum(
    version: &[u8],
    id: &str,
    unsigned: &str,
    key: &[u8; STREAMED_CURSOR_KEY_BYTES],
    mac_bytes: usize,
) -> String {
    let mut inner_pad = [HMAC_INNER_PAD; SHA256_BLOCK_BYTES];
    let mut outer_pad = [HMAC_OUTER_PAD; SHA256_BLOCK_BYTES];
    for (index, byte) in key.iter().enumerate() {
        inner_pad[index] ^= byte;
        outer_pad[index] ^= byte;
    }
    let mut inner = Sha256::new();
    inner.update(inner_pad);
    hash_field(&mut inner, version);
    hash_field(&mut inner, id.as_bytes());
    hash_field(&mut inner, unsigned.as_bytes());
    let mut outer = Sha256::new();
    outer.update(outer_pad);
    outer.update(inner.finalize());
    outer.finalize()[..mac_bytes].iter().map(|byte| format!("{byte:02x}")).collect()
}

fn hash_field(hasher: &mut Sha256, value: &[u8]) {
    hasher.update((value.len() as u64).to_be_bytes());
    hasher.update(value);
}
