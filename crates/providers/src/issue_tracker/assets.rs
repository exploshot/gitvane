use super::{
    REQUEST_CAPACITY_UNAVAILABLE, REQUEST_LIMIT, TrackerClient, ValidatedTrackerConnection,
    config::within_base_path, failure, parser, read_body, validate_issue_id,
};
use crate::contract::auth::ApiToken;
use crate::image_download::{
    DownloadError, MAX_URL_BYTES, bounded_body, description_png, download_image,
};
use crate::transport::MAX_RESPONSE_BYTES;
use crate::wire;
use image::{ImageEncoder, ImageFormat, ImageReader, Limits};
use reqwest::{Response, StatusCode, Url, header::AUTHORIZATION};
use serde_json::Value;
use sha2::{Digest, Sha256};
use shared_errors::Result;
use shared_types::{TrackerAsset, TrackerIssuePreview};
use std::collections::HashMap;
use std::io::{Cursor, Write};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

const MAX_CONNECTIONS: usize = 64;
const MAX_ENTRIES: usize = 256;
const MAX_CACHE_BYTES: usize = 8 * 1024 * 1024;
const MAX_INPUT_BYTES: usize = 256 * 1024;
const MAX_OUTPUT_BYTES: usize = 1024 * 1024;
const MAX_DIMENSION: u32 = 512;
const MAX_DECODE_ALLOCATION: u64 = 4 * 1024 * 1024;
const PERCENT_ENCODING_RADIX: u32 = 16;
const ID_BYTES: usize = 16;
const ASSET_TTL: Duration = Duration::from_secs(300);
const ATTACHMENT_FILES_PATH: &str = "api/files/";
const ATTACHMENT_FIELDS: &str = "name,url";
const ATTACHMENT_PAGE_SIZE: &str = "100";
const ATTACHMENT_SUBJECT: &str = "issue attachment";
const ATTACHMENT_UNAVAILABLE: &str = "issue attachment is unavailable";

#[derive(Default)]
pub struct TrackerAssets {
    state: Mutex<State>,
}
#[derive(Default)]
struct State {
    generations: HashMap<String, (String, u64)>,
    next: u64,
    sequence: u64,
    entries: HashMap<String, Entry>,
}
#[derive(Clone)]
pub(super) struct AssetGeneration {
    account: String,
    number: u64,
}
struct Entry {
    connection_id: String,
    account: String,
    generation: u64,
    issue_id: String,
    url: Url,
    bytes: Option<Cached>,
    sequence: u64,
}

struct Cached {
    bytes: Arc<Vec<u8>>,
    stored: Instant,
}

impl TrackerAssets {
    pub fn invalidate_connection(&self, connection_id: &str) -> Result<()> {
        let mut state = self.lock()?;
        invalidate(&mut state, connection_id);
        Ok(())
    }
    pub(super) fn snapshot(
        &self,
        connection: &ValidatedTrackerConnection,
        token: &ApiToken,
    ) -> Result<AssetGeneration> {
        let mut state = self.lock()?;
        let id = &connection.connection().connection_id;
        let mut digest = Sha256::new();
        digest.update(connection.credential_account().as_bytes());
        digest.update([0]);
        digest.update(token.expose_bytes());
        let account = format!("{:x}", digest.finalize());
        if let Some((registered, number)) = state.generations.get(id) {
            if registered == &account {
                return Ok(AssetGeneration { account, number: *number });
            }
            invalidate(&mut state, id);
        }
        if state.generations.len() >= MAX_CONNECTIONS {
            let oldest = state
                .generations
                .iter()
                .min_by_key(|(_, (_, number))| *number)
                .map(|(id, _)| id.clone())
                .ok_or_else(|| failure("asset connection state invalid"))?;
            invalidate(&mut state, &oldest);
        }
        state.next =
            state.next.checked_add(1).ok_or_else(|| failure("asset generation exhausted"))?;
        let number = state.next;
        state.generations.insert(id.clone(), (account.clone(), number));
        Ok(AssetGeneration { account, number })
    }
    pub(super) fn attach(
        &self,
        connection: &ValidatedTrackerConnection,
        generation: &AssetGeneration,
        issue: &mut TrackerIssuePreview,
        value: &Value,
    ) -> Result<()> {
        let mut state = self.lock()?;
        current(&state, connection, generation)?;
        let project = wire::object(value, "project")?;
        issue.project.icon = register(
            &mut state,
            connection,
            generation,
            &issue.issue_id,
            optional_asset_text(project, "iconUrl")?,
        )?;
        for field in parser::optional_list(value, "customFields")? {
            if wire::text(field, "name")? != "Assignee" {
                continue;
            }
            let users: Vec<&Value> = match parser::optional_value(field, "value") {
                Value::Null => Vec::new(),
                Value::Array(users) => users.iter().collect(),
                user @ Value::Object(_) => vec![user],
                _ => return Err(wire::rejected("Assignee")),
            };
            for user in users {
                let login = wire::text(user, "login")?;
                let assignee = issue
                    .assignees
                    .iter_mut()
                    .find(|assignee| assignee.login == login)
                    .ok_or_else(|| failure("asset assignee identity mismatch"))?;
                assignee.avatar = register(
                    &mut state,
                    connection,
                    generation,
                    &issue.issue_id,
                    optional_asset_text(user, "avatarUrl")?,
                )?;
            }
        }
        Ok(())
    }
    fn lock(&self) -> Result<MutexGuard<'_, State>> {
        self.state.lock().map_err(|_| failure("asset state unavailable"))
    }
}

impl TrackerClient {
    pub fn with_assets(mut self, assets: Arc<TrackerAssets>) -> Result<Self> {
        self.asset_generation = assets.snapshot(&self.connection, &self.token)?;
        self.assets = assets;
        Ok(self)
    }
    pub async fn asset(&self, issue_id: &str, asset_id: &str) -> Result<Vec<u8>> {
        validate_issue_id(issue_id)?;
        if asset_id.len() != ID_BYTES * 2
            || !asset_id.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Err(failure("invalid tracker asset identity"));
        }
        let url = {
            let state = self.assets.lock()?;
            let entry =
                lookup(&state, &self.connection, &self.asset_generation, issue_id, asset_id)?;
            if let Some(bytes) = &entry.bytes
                && bytes.stored.elapsed() < ASSET_TTL
            {
                return Ok(bytes.bytes.as_ref().clone());
            }
            entry.url.clone()
        };
        let permit = REQUEST_LIMIT
            .acquire()
            .await
            .map_err(|_| failure("asset request capacity unavailable"))?;
        {
            let state = self.assets.lock()?;
            lookup(&state, &self.connection, &self.asset_generation, issue_id, asset_id)?;
        }
        let response = self
            .client
            .get(url)
            .header(AUTHORIZATION, self.token.bearer_header_value()?)
            .send()
            .await
            .map_err(|_| failure("could not fetch tracker asset"))?;
        let downloaded = download_image(response, MAX_INPUT_BYTES, "tracker asset", failure)
            .await
            .map_err(DownloadError::into_error)?;
        let (format, input) = (downloaded.format, downloaded.bytes);
        let bytes = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            normalize(&input, format)
        })
        .await
        .map_err(|_| failure("tracker asset decoding worker failed"))??;
        let mut state = self.assets.lock()?;
        lookup(&state, &self.connection, &self.asset_generation, issue_id, asset_id)?;
        while state
            .entries
            .values()
            .filter_map(|entry| entry.bytes.as_ref())
            .map(|bytes| bytes.bytes.len())
            .sum::<usize>()
            + bytes.len()
            > MAX_CACHE_BYTES
        {
            let oldest = state
                .entries
                .iter()
                .filter(|(_, entry)| entry.bytes.is_some())
                .min_by_key(|(_, entry)| entry.sequence)
                .map(|(id, _)| id.clone())
                .ok_or_else(|| failure("asset byte cache state invalid"))?;
            state
                .entries
                .get_mut(&oldest)
                .ok_or_else(|| failure("asset byte cache entry missing"))?
                .bytes = None;
        }
        let sequence = sequence(&mut state)?;
        let entry = state
            .entries
            .get_mut(asset_id)
            .ok_or_else(|| failure("tracker asset no longer registered"))?;
        entry.bytes = Some(Cached { bytes: Arc::new(bytes.clone()), stored: Instant::now() });
        entry.sequence = sequence;
        Ok(bytes)
    }

    pub async fn attachment_image(&self, issue_id: &str, name: &str) -> Result<Vec<u8>> {
        validate_issue_id(issue_id)?;
        let permit =
            REQUEST_LIMIT.acquire().await.map_err(|_| failure(REQUEST_CAPACITY_UNAVAILABLE))?;
        let mut listing =
            self.connection.endpoint(&format!("api/issues/{issue_id}/attachments"))?;
        listing
            .query_pairs_mut()
            .append_pair("fields", ATTACHMENT_FIELDS)
            .append_pair("$top", ATTACHMENT_PAGE_SIZE);
        let listing = read_body(self.authorized(listing).await?)
            .await
            .map_err(|_| failure(ATTACHMENT_UNAVAILABLE))?;
        let url = attachment_image_url(&self.connection, &listing, name)?
            .ok_or_else(|| failure(ATTACHMENT_UNAVAILABLE))?;
        let response = self.authorized(url).await?;
        let bytes = bounded_body(response, MAX_RESPONSE_BYTES, ATTACHMENT_SUBJECT, failure)
            .await
            .map_err(DownloadError::into_error)?;
        drop(permit);
        description_png(bytes).await
    }

    async fn authorized(&self, url: Url) -> Result<Response> {
        let response = self
            .client
            .get(url)
            .header(AUTHORIZATION, self.token.bearer_header_value()?)
            .send()
            .await
            .map_err(|_| failure(ATTACHMENT_UNAVAILABLE))?;
        if response.status() != StatusCode::OK {
            return Err(failure(ATTACHMENT_UNAVAILABLE));
        }
        Ok(response)
    }
}

pub fn attachment_image_url(
    connection: &ValidatedTrackerConnection,
    listing: &Value,
    name: &str,
) -> Result<Option<Url>> {
    let rows = wire::root_list(listing, "attachments")?;
    let Some(row) = rows.iter().find(|row| row.get("name").and_then(Value::as_str) == Some(name))
    else {
        return Ok(None);
    };
    let Some(raw) = optional_asset_text(row, "url")? else { return Ok(None) };
    let files = connection.endpoint(ATTACHMENT_FILES_PATH)?;
    Ok(asset_url(connection, &raw)?.filter(|url| url.path().starts_with(files.path())))
}

fn register(
    state: &mut State,
    connection: &ValidatedTrackerConnection,
    generation: &AssetGeneration,
    issue_id: &str,
    raw: Option<String>,
) -> Result<Option<TrackerAsset>> {
    let Some(raw) = raw else { return Ok(None) };
    let Some(url) = asset_url(connection, &raw)? else { return Ok(None) };
    if let Some((id, _)) = state.entries.iter().find(|(_, entry)| {
        entry.account == generation.account
            && entry.generation == generation.number
            && entry.issue_id == issue_id
            && entry.url == url
    }) {
        return Ok(Some(TrackerAsset { asset_id: id.clone() }));
    }
    let mut digest = Sha256::new();
    digest.update(generation.account.as_bytes());
    digest.update(generation.number.to_be_bytes());
    digest.update(issue_id.as_bytes());
    digest.update(url.as_str().as_bytes());
    let identity = digest.finalize();
    let id: String = identity[..ID_BYTES].iter().map(|byte| format!("{byte:02x}")).collect();
    if state.entries.contains_key(&id) {
        return Err(failure("asset identity collision"));
    }
    if state.entries.len() >= MAX_ENTRIES {
        let oldest = state
            .entries
            .iter()
            .min_by_key(|(_, entry)| entry.sequence)
            .map(|(id, _)| id.clone())
            .ok_or_else(|| failure("asset registry state invalid"))?;
        state.entries.remove(&oldest);
    }
    let sequence = sequence(state)?;
    state.entries.insert(
        id.clone(),
        Entry {
            connection_id: connection.connection().connection_id.clone(),
            account: generation.account.clone(),
            generation: generation.number,
            issue_id: issue_id.into(),
            url,
            bytes: None,
            sequence,
        },
    );
    Ok(Some(TrackerAsset { asset_id: id }))
}
fn lookup<'a>(
    state: &'a State,
    connection: &ValidatedTrackerConnection,
    generation: &AssetGeneration,
    issue_id: &str,
    id: &str,
) -> Result<&'a Entry> {
    current(state, connection, generation)?;
    let entry = state.entries.get(id).ok_or_else(|| failure("tracker asset is not registered"))?;
    if entry.account != generation.account
        || entry.generation != generation.number
        || entry.issue_id != issue_id
    {
        return Err(failure("tracker asset belongs to another issue or connection"));
    }
    Ok(entry)
}
fn current(
    state: &State,
    connection: &ValidatedTrackerConnection,
    generation: &AssetGeneration,
) -> Result<()> {
    if state.generations.get(&connection.connection().connection_id)
        != Some(&(generation.account.clone(), generation.number))
    {
        return Err(failure("tracker asset connection was invalidated"));
    }
    Ok(())
}
fn invalidate(state: &mut State, id: &str) {
    state.generations.remove(id);
    state.entries.retain(|_, entry| entry.connection_id != id);
}
fn sequence(state: &mut State) -> Result<u64> {
    state.sequence =
        state.sequence.checked_add(1).ok_or_else(|| failure("asset sequence exhausted"))?;
    Ok(state.sequence)
}
fn optional_asset_text(value: &Value, field: &str) -> Result<Option<String>> {
    match value.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(raw)) if raw.len() <= MAX_URL_BYTES => Ok(Some(raw.clone())),
        Some(_) => Err(wire::rejected(field)),
    }
}
fn safe_asset_path(path: &str) -> Result<bool> {
    for segment in path.split('/') {
        if segment == ".." {
            return Ok(false);
        }
        let mut decoded = Vec::with_capacity(segment.len());
        let mut bytes = segment.bytes();
        while let Some(byte) = bytes.next() {
            let byte = if byte == b'%' {
                let Some(high) = bytes
                    .next()
                    .and_then(|value| char::from(value).to_digit(PERCENT_ENCODING_RADIX))
                else {
                    return Ok(false);
                };
                let Some(low) = bytes
                    .next()
                    .and_then(|value| char::from(value).to_digit(PERCENT_ENCODING_RADIX))
                else {
                    return Ok(false);
                };
                (high * PERCENT_ENCODING_RADIX + low) as u8
            } else {
                byte
            };
            if byte.is_ascii_control() || matches!(byte, b'/' | b'\\') {
                return Ok(false);
            }
            decoded.push(byte);
        }
        let Ok(decoded) = std::str::from_utf8(&decoded) else {
            return Ok(false);
        };
        if decoded.as_bytes().windows(3).any(|bytes| {
            bytes[0] == b'%' && bytes[1].is_ascii_hexdigit() && bytes[2].is_ascii_hexdigit()
        }) {
            return Err(failure("tracker asset path contains nested encoding"));
        }
        if matches!(decoded, "." | "..") || decoded.chars().any(char::is_control) {
            return Ok(false);
        }
    }
    Ok(true)
}
fn asset_url(connection: &ValidatedTrackerConnection, raw: &str) -> Result<Option<Url>> {
    if raw.is_empty()
        || raw.len() > MAX_URL_BYTES
        || raw.chars().any(|c| c.is_control() || c.is_whitespace())
        || raw.contains('\\')
    {
        return Ok(None);
    }
    let raw_path =
        raw.split(['?', '#']).next().ok_or_else(|| failure("tracker asset path missing"))?;
    if !safe_asset_path(raw_path)? {
        return Ok(None);
    }
    let base = Url::parse(&connection.connection().base_url)
        .map_err(|_| failure("asset connection URL invalid"))?;
    let url = match base.join(raw) {
        Ok(url) => url,
        Err(_) => return Ok(None),
    };
    if url.scheme() != "https" || url.origin() != base.origin() || !within_base_path(&base, &url) {
        return Ok(None);
    }
    if !url.username().is_empty() || url.password().is_some() || url.fragment().is_some() {
        return Ok(None);
    }
    if !safe_asset_path(url.path())? {
        return Ok(None);
    }
    Ok(Some(url))
}
pub(crate) fn normalize(input: &[u8], format: ImageFormat) -> Result<Vec<u8>> {
    if input.len() > MAX_INPUT_BYTES
        || image::guess_format(input).map_err(|_| failure("tracker asset signature invalid"))?
            != format
    {
        return Err(failure("tracker asset format mismatch"));
    }
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_DIMENSION);
    limits.max_image_height = Some(MAX_DIMENSION);
    limits.max_alloc = Some(MAX_DECODE_ALLOCATION);
    let mut reader = ImageReader::with_format(Cursor::new(input), format);
    reader.limits(limits);
    let image = reader
        .decode()
        .map_err(|_| failure("tracker asset dimensions or encoding invalid"))?
        .to_rgba8();
    let mut output = BoundedOutput(Vec::new());
    image::codecs::png::PngEncoder::new(&mut output)
        .write_image(image.as_raw(), image.width(), image.height(), image::ExtendedColorType::Rgba8)
        .map_err(|_| failure("tracker asset normalization failed"))?;
    Ok(output.0)
}
struct BoundedOutput(Vec<u8>);
impl Write for BoundedOutput {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if bytes.len() > MAX_OUTPUT_BYTES - self.0.len() {
            return Err(std::io::Error::other("normalized tracker asset exceeds byte limit"));
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
