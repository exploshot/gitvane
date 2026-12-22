use std::sync::Arc;

use reqwest::Url;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use shared_errors::{Error, ModelKeyRefusal, Result};
use shared_types::account_registry::{RunSpendingLimit, UNITS_PER_TOKEN};
use store::{RunSpending, SpendingAdmission, SqlStore};

use crate::egress::{MESSAGES_RESOURCE, refused};
use crate::model_keys::ModelPrice;

const MICRO_USD_PER_USD: f64 = 1_000_000.0;
const TOKENS_PER_PRICE_UNIT: f64 = 1_000_000.0;
const UNITS_PER_CACHED_TOKEN: u64 = 1;
const DEFAULT_REPLY_TOKENS: u64 = 16_000;
const LEAST_REPLY_TOKENS: u64 = 1_024;
const LEAST_THINKING_TOKENS: u64 = 1_024;
const THINKING_BUDGETS: [(&str, &str); 2] =
    [("thinking", "budget_tokens"), ("reasoning", "max_tokens")];
const BYTES_PER_TEXT_TOKEN: usize = 3;
const MESSAGES_TOKENS_PER_IMAGE: usize = 4_784;
const RESPONSES_TOKENS_PER_IMAGE: usize = 16_000;
const MAX_REPLY_LINE_BYTES: usize = 4 * 1024 * 1024;
const STREAM_DATA_PREFIX: &[u8] = b"data:";
const USAGE_FIELD: &[u8] = b"\"usage\"";
const MODEL_FIELD: &str = "model";
const TOOLS_FIELD: &str = "tools";
const TYPE_FIELD: &str = "type";
const PROVIDER_FIELD: &str = "provider";
const MESSAGES_REPLY_LIMIT: &str = "max_tokens";
const RESPONSES_REPLY_LIMIT: &str = "max_output_tokens";
const SURCHARGED_FIELDS: [&str; 3] = ["service_tier", "speed", "context_management"];
const UNCOUNTED_FIELDS: [&str; 11] = [
    "models",
    "route",
    "plugins",
    "fallbacks",
    "previous_response_id",
    "conversation",
    "prompt",
    "mcp_servers",
    "container",
    "web_search_options",
    "background",
];
const LOCAL_TOOLS: [&str; 10] = [
    "function",
    "custom",
    "namespace",
    "local_shell",
    "apply_patch",
    "tool_search",
    "bash_",
    "text_editor_",
    "memory_",
    "computer_",
];
const CONTENT_FIELDS: [&str; 3] = ["messages", "input", "system"];
const NESTED_CONTENT_FIELDS: [&str; 2] = ["content", "output"];
const LINKED_CONTENT_FIELDS: [&str; 3] = ["file_id", "file_url", "file_data"];
const LINKED_ITEM: &str = "item_reference";
const IMAGE_URL_FIELD: &str = "image_url";
const URL_FIELD: &str = "url";
const INLINE_URL_PREFIX: &str = "data:image/";
const SOURCE_FIELD: &str = "source";
const IMAGE_PART: &str = "image";
const INLINE_SOURCE: &str = "base64";
const DATA_FIELD: &str = "data";
const TEXT_SOURCE: &str = "text";

fn content_parts<'a>(value: &'a Value, parts: &mut Vec<&'a Value>) {
    match value {
        Value::Array(items) => items.iter().for_each(|item| content_parts(item, parts)),
        Value::Object(fields) => {
            parts.push(value);
            for nested in NESTED_CONTENT_FIELDS.iter().filter_map(|field| fields.get(*field)) {
                content_parts(nested, parts);
            }
        }
        _ => {}
    }
}

fn set(value: &Value) -> bool {
    !matches!(value, Value::Null | Value::Bool(false))
}

fn image_address(part: &Value) -> Option<&str> {
    let image = part.get(IMAGE_URL_FIELD)?;
    image.as_str().or_else(|| image.get(URL_FIELD)?.as_str())
}

fn picture_data(part: &Value) -> Option<&str> {
    image_address(part).or_else(|| {
        let source = part.get(SOURCE_FIELD)?;
        let inline = source.get(TYPE_FIELD).and_then(Value::as_str) == Some(INLINE_SOURCE);
        source.get(DATA_FIELD).filter(|_| inline)?.as_str()
    })
}

fn outside_the_request(part: &Value) -> bool {
    let kind = part.get(TYPE_FIELD).and_then(Value::as_str);
    let source = part.get(SOURCE_FIELD).and_then(|source| source.get(TYPE_FIELD)?.as_str());
    kind == Some(LINKED_ITEM)
        || LINKED_CONTENT_FIELDS.iter().any(|field| part.get(*field).is_some_and(set))
        || image_address(part).is_some_and(|address| !address.starts_with(INLINE_URL_PREFIX))
        || !matches!(
            (kind, source),
            (_, None | Some(TEXT_SOURCE)) | (Some(IMAGE_PART), Some(INLINE_SOURCE))
        )
}

fn runs_locally(tool: &Value) -> bool {
    tool.get(TYPE_FIELD)
        .and_then(Value::as_str)
        .is_none_or(|kind| LOCAL_TOOLS.iter().any(|local| kind.starts_with(local)))
}

fn price_per_million(price: f64) -> f64 {
    (price * TOKENS_PER_PRICE_UNIT * MICRO_USD_PER_USD).ceil() / MICRO_USD_PER_USD
}

struct CountedRequest {
    fields: Map<String, Value>,
    reply_limit: &'static str,
    reply_tokens: u64,
    input_units: u64,
    units_per_reply_token: f64,
}

impl CountedRequest {
    fn units(&self, reply_tokens: u64) -> u64 {
        let reply = (self.units_per_reply_token * reply_tokens as f64).ceil() as u64;
        self.input_units.saturating_add(reply)
    }

    fn thinking_budget(&mut self) -> Option<&mut Value> {
        let (field, budget) = THINKING_BUDGETS.into_iter().find(|(field, budget)| {
            self.fields.get(*field).and_then(|thinking| thinking.get(*budget)?.as_u64()).is_some()
        })?;
        self.fields.get_mut(field)?.get_mut(budget)
    }

    fn least_reply_tokens(&mut self) -> u64 {
        let thinking = self.thinking_budget().map_or(0, |_| LEAST_THINKING_TOKENS);
        self.reply_tokens.min(LEAST_REPLY_TOKENS + thinking)
    }

    fn within(mut self, units: u64) -> Result<Vec<u8>> {
        if units < self.units(self.reply_tokens) {
            let affordable = units.saturating_sub(self.input_units) as f64;
            let reply_tokens = ((affordable / self.units_per_reply_token).floor() as u64)
                .max(self.least_reply_tokens());
            self.fields.insert(self.reply_limit.to_owned(), reply_tokens.into());
            let most_thinking = reply_tokens.saturating_sub(LEAST_REPLY_TOKENS);
            if let Some(budget) = self.thinking_budget()
                && budget.as_u64().is_some_and(|tokens| tokens > most_thinking)
            {
                *budget = most_thinking.into();
            }
        }
        serde_json::to_vec(&self.fields).map_err(|_| refused())
    }
}

pub struct RunSpendMeter {
    store: Arc<SqlStore>,
    spending: RunSpending,
    models: Vec<String>,
    price: Option<ModelPrice>,
}

impl RunSpendMeter {
    pub fn new(
        store: Arc<SqlStore>,
        spending: RunSpending,
        models: Vec<String>,
        price: Option<ModelPrice>,
    ) -> Result<Self> {
        if matches!(spending.limit, RunSpendingLimit::UsdCents(_)) && price.is_none() {
            return Err(Error::ModelKeyRefused { reason: ModelKeyRefusal::PriceUnknown });
        }
        Ok(Self { store, spending, models, price })
    }

    pub(crate) async fn begin(
        self: Arc<Self>,
        url: &Url,
        body: &[u8],
    ) -> Result<(SpendReservation, Vec<u8>)> {
        let mut request = self.counted(url, body)?;
        let least_reply_tokens = request.least_reply_tokens();
        let least = request.units(least_reply_tokens);
        let most = request.units(request.reply_tokens);
        let reservation = tokio::spawn(self.claim(least, most)).await.map_err(|_| refused())??;
        let body = request.within(reservation.reserved)?;
        Ok((reservation, body))
    }

    async fn claim(self: Arc<Self>, least: u64, most: u64) -> Result<SpendReservation> {
        let admission = self.store.claim_run_spending(self.spending.clone(), least, most).await?;
        let reason = match admission {
            SpendingAdmission::Reserved(reserved) => {
                return Ok(SpendReservation {
                    meter: self,
                    reserved,
                    usage: Usage::default(),
                    reported: false,
                    completed: false,
                    waived: true,
                    settled: false,
                    line: Some(Vec::new()),
                });
            }
            SpendingAdmission::Busy => ModelKeyRefusal::RateLimited,
            SpendingAdmission::Exhausted => ModelKeyRefusal::SpendingLimit,
        };
        Err(Error::ModelKeyRefused { reason })
    }

    fn counted(&self, url: &Url, body: &[u8]) -> Result<CountedRequest> {
        let mut request: Map<String, Value> =
            serde_json::from_slice(body).map_err(|_| refused())?;
        let model = request.get(MODEL_FIELD).and_then(Value::as_str).ok_or_else(refused)?;
        let mut parts = Vec::new();
        for content in CONTENT_FIELDS.iter().filter_map(|field| request.get(*field)) {
            content_parts(content, &mut parts);
        }
        if !self.models.iter().any(|allowed| allowed == model)
            || UNCOUNTED_FIELDS.iter().any(|field| request.get(*field).is_some_and(set))
            || parts.iter().any(|part| outside_the_request(part))
        {
            return Err(refused());
        }
        let pictures: Vec<&str> = parts.iter().filter_map(|part| picture_data(part)).collect();
        let images = pictures.len();
        let picture_bytes: usize = pictures.iter().map(|data| data.len()).sum();
        for field in SURCHARGED_FIELDS {
            request.remove(field);
        }
        if let Some(Value::Array(tools)) = request.get_mut(TOOLS_FIELD) {
            tools.retain(runs_locally);
        }
        let (reply_limit, tokens_per_image) = if url.path().ends_with(MESSAGES_RESOURCE) {
            (MESSAGES_REPLY_LIMIT, MESSAGES_TOKENS_PER_IMAGE)
        } else {
            (RESPONSES_REPLY_LIMIT, RESPONSES_TOKENS_PER_IMAGE)
        };
        let reply_tokens = match request.get(reply_limit) {
            Some(tokens) if set(tokens) => tokens.as_u64().ok_or_else(refused)?,
            Some(_) | None => {
                let longest = self.price.as_ref().and_then(|price| price.longest_reply_tokens);
                let tokens =
                    longest.map_or(DEFAULT_REPLY_TOKENS, |most| most.min(DEFAULT_REPLY_TOKENS));
                request.insert(reply_limit.to_owned(), tokens.into());
                tokens
            }
        };
        if let Some(price) = &self.price {
            let highest = json!({ "max_price": {
                "prompt": price_per_million(price.input),
                "completion": price_per_million(price.output),
            }});
            request.insert(PROVIDER_FIELD.to_owned(), highest);
        }
        let body = serde_json::to_vec(&request).map_err(|_| refused())?;
        let text_tokens = body.len().saturating_sub(picture_bytes).div_ceil(BYTES_PER_TEXT_TOKEN);
        let input_tokens = images.saturating_mul(tokens_per_image).saturating_add(text_tokens);
        let (input_units, units_per_reply_token) = match &self.price {
            Some(price) => {
                let cost =
                    price.input * input_tokens as f64 + price.image * images as f64 + price.request;
                ((cost * MICRO_USD_PER_USD).ceil() as u64, price.output * MICRO_USD_PER_USD)
            }
            None => {
                let tokens = u64::try_from(input_tokens).map_err(|_| refused())?;
                (tokens.saturating_mul(UNITS_PER_TOKEN), UNITS_PER_TOKEN as f64)
            }
        };
        Ok(CountedRequest {
            fields: request,
            reply_limit,
            reply_tokens,
            input_units,
            units_per_reply_token,
        })
    }

    async fn settle(&self, reserved: u64, charged: u64) -> Result<()> {
        self.store.settle_run_spending(self.spending.clone(), reserved, charged).await
    }
}

#[derive(Deserialize)]
struct Reply {
    usage: Option<Usage>,
    message: Option<Nested>,
    response: Option<Nested>,
}

#[derive(Deserialize)]
struct Nested {
    usage: Option<Usage>,
}

#[derive(Clone, Copy, Default, Deserialize)]
struct Usage {
    input_tokens: Option<u64>,
    output_tokens: Option<u64>,
    cache_creation_input_tokens: Option<u64>,
    cache_read_input_tokens: Option<u64>,
    input_tokens_details: Option<InputDetails>,
    cost: Option<f64>,
}

#[derive(Clone, Copy, Deserialize)]
struct InputDetails {
    cached_tokens: Option<u64>,
}

impl Usage {
    fn merge(&mut self, later: Self) {
        self.input_tokens = self.input_tokens.max(later.input_tokens);
        self.output_tokens = self.output_tokens.max(later.output_tokens);
        self.cache_creation_input_tokens =
            self.cache_creation_input_tokens.max(later.cache_creation_input_tokens);
        self.cache_read_input_tokens =
            self.cache_read_input_tokens.max(later.cache_read_input_tokens);
        self.input_tokens_details = later.input_tokens_details.or(self.input_tokens_details);
        self.cost = later.cost.or(self.cost);
    }

    fn units(&self, limit: RunSpendingLimit) -> Option<u64> {
        match limit {
            RunSpendingLimit::UsdCents(_) => self
                .cost
                .filter(|cost| cost.is_finite() && *cost >= 0.0)
                .map(|cost| (cost * MICRO_USD_PER_USD).ceil() as u64),
            RunSpendingLimit::Tokens(_) => {
                let input = self.input_tokens?;
                let included = self.input_tokens_details.and_then(|details| details.cached_tokens);
                let fresh = included.map_or(input, |cached| input.saturating_sub(cached));
                let full = [Some(fresh), self.output_tokens, self.cache_creation_input_tokens];
                let cached = [included, self.cache_read_input_tokens];
                let total = |counts: &[Option<u64>], weight: u64| {
                    counts.iter().flatten().fold(0_u64, |sum, tokens| {
                        sum.saturating_add(tokens.saturating_mul(weight))
                    })
                };
                Some(
                    total(&full, UNITS_PER_TOKEN)
                        .saturating_add(total(&cached, UNITS_PER_CACHED_TOKEN)),
                )
            }
        }
    }
}

pub(crate) struct SpendReservation {
    meter: Arc<RunSpendMeter>,
    reserved: u64,
    usage: Usage,
    reported: bool,
    completed: bool,
    waived: bool,
    settled: bool,
    line: Option<Vec<u8>>,
}

impl SpendReservation {
    pub(crate) fn sent(&mut self) {
        self.waived = false;
    }

    pub(crate) fn waive(&mut self) {
        self.waived = true;
    }

    pub(crate) fn observe(&mut self, chunk: &[u8]) {
        for part in chunk.split_inclusive(|byte| *byte == b'\n') {
            if let Some(line) = &mut self.line {
                if part.len() > MAX_REPLY_LINE_BYTES - line.len() {
                    self.line = None;
                } else {
                    line.extend_from_slice(part);
                }
            }
            if part.ends_with(b"\n") {
                self.read_line();
            }
        }
    }

    pub(crate) async fn settle(mut self) -> Result<()> {
        self.read_line();
        self.completed = true;
        self.settled = true;
        self.meter.settle(self.reserved, self.charge()).await
    }

    fn read_line(&mut self) {
        let Some(line) = self.line.replace(Vec::new()) else { return };
        if !line.windows(USAGE_FIELD.len()).any(|window| window == USAGE_FIELD) {
            return;
        }
        let payload = match line.split_at_checked(STREAM_DATA_PREFIX.len()) {
            Some((STREAM_DATA_PREFIX, data)) => data,
            _ => line.as_slice(),
        };
        match serde_json::from_slice::<Reply>(payload) {
            Ok(reply) => {
                let started = reply.message.and_then(|message| message.usage);
                let last = reply.response.and_then(|response| response.usage).or(reply.usage);
                self.reported |= last.is_some();
                for usage in [started, last].into_iter().flatten() {
                    self.usage.merge(usage);
                }
            }
            Err(_) => self.reported = false,
        }
    }

    fn charge(&self) -> u64 {
        if self.waived {
            return 0;
        }
        match self.usage.units(self.meter.spending.limit) {
            Some(seen) if self.reported && self.completed => seen,
            Some(seen) => seen.max(self.reserved),
            None => self.reserved,
        }
    }
}

impl Drop for SpendReservation {
    fn drop(&mut self) {
        if self.settled {
            return;
        }
        let (meter, reserved, charged) = (Arc::clone(&self.meter), self.reserved, self.charge());
        match tokio::runtime::Handle::try_current() {
            Ok(runtime) => {
                runtime.spawn(async move {
                    if let Err(error) = meter.settle(reserved, charged).await {
                        tracing::warn!(%error, "an interrupted model request stays reserved");
                    }
                });
            }
            Err(error) => {
                tracing::warn!(%error, "an interrupted model request stays reserved");
            }
        }
    }
}
