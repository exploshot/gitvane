use std::sync::Arc;

use reqwest::Url;
use serde::Deserialize;
use serde_json::json;
use shared_errors::{Error, ModelKeyRefusal, Result};
use shared_types::account_registry::{RunSpendingLimit, UNITS_PER_TOKEN};
use store::{RunSpending, SpendingAdmission, SqlStore};

use crate::egress::{MESSAGES_RESOURCE, gemini_target, refused};
use crate::model_keys::ModelPrice;
use crate::model_request::{Content, Fields, set};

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
const USAGE_FIELDS: [&[u8]; 2] = [b"\"usage\"", b"\"usageMetadata\""];
const GEMINI_UNCOUNTED_FIELDS: [&str; 3] = ["cachedContent", "cached_content", "generation_config"];
const GEMINI_UNCOUNTED_CONFIG: [&str; 2] = ["max_output_tokens", "candidate_count"];
const GEMINI_SURCHARGED_FIELDS: [&str; 2] = ["serviceTier", "service_tier"];
const GEMINI_CONFIG_FIELD: &str = "generationConfig";
const GEMINI_REPLY_LIMIT: &str = "maxOutputTokens";
const GEMINI_CANDIDATES_FIELD: &str = "candidateCount";
const MODEL_FIELD: &str = "model";
const TOOLS_FIELD: &str = "tools";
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
const CONTENT_FIELDS: [&str; 3] = ["messages", "input", "system"];

fn self_contained(request: &Fields<'_>) -> Result<Content> {
    let mut content = Content::default();
    for value in CONTENT_FIELDS.iter().filter_map(|field| request.get(field)) {
        content.read(value)?;
    }
    if UNCOUNTED_FIELDS.iter().any(|field| request.get(field).is_some_and(set))
        || content.outside_the_request
    {
        return Err(refused());
    }
    Ok(content)
}

pub(crate) fn require_self_contained(body: &[u8]) -> Result<()> {
    self_contained(&Fields::parse(body)?).map(drop)
}

fn price_per_million(price: f64) -> f64 {
    (price * TOKENS_PER_PRICE_UNIT * MICRO_USD_PER_USD).ceil() / MICRO_USD_PER_USD
}

fn contains(bytes: &[u8], field: &[u8]) -> bool {
    bytes.windows(field.len()).any(|window| window == field)
}

struct Thinking {
    field: &'static str,
    budget_field: &'static str,
    budget: u64,
}

fn thinking_of(fields: &Fields<'_>) -> Result<Option<Thinking>> {
    for (field, budget_field) in THINKING_BUDGETS {
        let Some(value) = fields.get(field) else { continue };
        let budget = Fields::of(value)?.and_then(|thinking| {
            serde_json::from_str::<u64>(thinking.get(budget_field)?.get()).ok()
        });
        if let Some(budget) = budget {
            return Ok(Some(Thinking { field, budget_field, budget }));
        }
    }
    Ok(None)
}

struct CountedRequest<'a> {
    fields: Fields<'a>,
    thinking: Option<Thinking>,
    reply_parent: Option<&'static str>,
    reply_limit: &'static str,
    reply_tokens: u64,
    input_units: u64,
    units_per_reply_token: f64,
}

impl CountedRequest<'_> {
    fn units(&self, reply_tokens: u64) -> u64 {
        let reply = (self.units_per_reply_token * reply_tokens as f64).ceil() as u64;
        self.input_units.saturating_add(reply)
    }

    fn least_reply_tokens(&self) -> u64 {
        let thinking = self.thinking.as_ref().map_or(0, |_| LEAST_THINKING_TOKENS);
        self.reply_tokens.min(LEAST_REPLY_TOKENS + thinking)
    }

    fn limit_reply(&mut self, reply_tokens: u64) -> Result<()> {
        let Some(parent) = self.reply_parent else {
            return self.fields.put(self.reply_limit, &reply_tokens);
        };
        let held = self.fields.get(parent).ok_or_else(refused)?.to_owned();
        let mut nested = Fields::parse(held.get().as_bytes())?;
        nested.put(self.reply_limit, &reply_tokens)?;
        self.fields.put(parent, &nested)
    }

    fn within(mut self, units: u64) -> Result<Vec<u8>> {
        if units < self.units(self.reply_tokens) {
            let affordable = units.saturating_sub(self.input_units) as f64;
            let reply_tokens = ((affordable / self.units_per_reply_token).floor() as u64)
                .max(self.least_reply_tokens());
            self.limit_reply(reply_tokens)?;
            let most_thinking = reply_tokens.saturating_sub(LEAST_REPLY_TOKENS);
            if let Some(thinking) = &self.thinking
                && thinking.budget > most_thinking
                && let Some(value) = self.fields.get(thinking.field)
            {
                let value = value.to_owned();
                let mut lowered = Fields::parse(value.get().as_bytes())?;
                lowered.put(thinking.budget_field, &most_thinking)?;
                self.fields.put(thinking.field, &lowered)?;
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
        let request = self.counted(url, body)?;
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

    fn counted_gemini<'a>(&self, body: &'a [u8]) -> Result<CountedRequest<'a>> {
        let mut request = Fields::parse(body)?;
        let uncounted =
            GEMINI_UNCOUNTED_FIELDS.iter().any(|field| request.get(field).is_some_and(set));
        if uncounted || self.price.is_some() {
            return Err(refused());
        }
        for field in GEMINI_SURCHARGED_FIELDS {
            request.remove(field);
        }
        request.keep_declared_functions(TOOLS_FIELD)?;
        if request.get(GEMINI_CONFIG_FIELD).is_none() {
            request.put(GEMINI_CONFIG_FIELD, &json!({}))?;
        }
        let held = request.get(GEMINI_CONFIG_FIELD).ok_or_else(refused)?.to_owned();
        let mut config = Fields::parse(held.get().as_bytes())?;
        if config.get(GEMINI_CANDIDATES_FIELD).is_some_and(|count| count.get() != "1")
            || GEMINI_UNCOUNTED_CONFIG.iter().any(|field| config.get(field).is_some())
        {
            return Err(refused());
        }
        let reply_tokens = match config.get(GEMINI_REPLY_LIMIT) {
            Some(tokens) if set(tokens) => {
                serde_json::from_str(tokens.get()).map_err(|_| refused())?
            }
            Some(_) | None => {
                config.put(GEMINI_REPLY_LIMIT, &DEFAULT_REPLY_TOKENS)?;
                request.put(GEMINI_CONFIG_FIELD, &config)?;
                DEFAULT_REPLY_TOKENS
            }
        };
        let text_tokens = request.encoded_len()?.div_ceil(BYTES_PER_TEXT_TOKEN);
        let input_tokens = u64::try_from(text_tokens).map_err(|_| refused())?;
        Ok(CountedRequest {
            fields: request,
            thinking: None,
            reply_parent: Some(GEMINI_CONFIG_FIELD),
            reply_limit: GEMINI_REPLY_LIMIT,
            reply_tokens,
            input_units: input_tokens.saturating_mul(UNITS_PER_TOKEN),
            units_per_reply_token: UNITS_PER_TOKEN as f64,
        })
    }

    fn counted<'a>(&self, url: &Url, body: &'a [u8]) -> Result<CountedRequest<'a>> {
        if gemini_target(url.path()).is_some() {
            return self.counted_gemini(body);
        }
        let mut request = Fields::parse(body)?;
        let model = request.text(MODEL_FIELD)?.ok_or_else(refused)?;
        if !self.models.contains(&model) {
            return Err(refused());
        }
        let Content { images, picture_bytes, .. } = self_contained(&request)?;
        for field in SURCHARGED_FIELDS {
            request.remove(field);
        }
        request.keep_local_tools(TOOLS_FIELD)?;
        let (reply_limit, tokens_per_image) = if url.path().ends_with(MESSAGES_RESOURCE) {
            (MESSAGES_REPLY_LIMIT, MESSAGES_TOKENS_PER_IMAGE)
        } else {
            (RESPONSES_REPLY_LIMIT, RESPONSES_TOKENS_PER_IMAGE)
        };
        let reply_tokens = match request.get(reply_limit) {
            Some(tokens) if set(tokens) => {
                serde_json::from_str(tokens.get()).map_err(|_| refused())?
            }
            Some(_) | None => {
                let longest = self.price.as_ref().and_then(|price| price.longest_reply_tokens);
                let tokens =
                    longest.map_or(DEFAULT_REPLY_TOKENS, |most| most.min(DEFAULT_REPLY_TOKENS));
                request.put(reply_limit, &tokens)?;
                tokens
            }
        };
        if let Some(price) = &self.price {
            let highest = json!({ "max_price": {
                "prompt": price_per_million(price.input),
                "completion": price_per_million(price.output),
            }});
            request.put(PROVIDER_FIELD, &highest)?;
        }
        let text_tokens =
            request.encoded_len()?.saturating_sub(picture_bytes).div_ceil(BYTES_PER_TEXT_TOKEN);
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
            thinking: thinking_of(&request)?,
            fields: request,
            reply_parent: None,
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
    #[serde(rename = "usageMetadata")]
    usage_metadata: Option<GeminiUsage>,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GeminiUsage {
    prompt_token_count: Option<u64>,
    candidates_token_count: Option<u64>,
    thoughts_token_count: Option<u64>,
    cached_content_token_count: Option<u64>,
}

impl From<GeminiUsage> for Usage {
    fn from(usage: GeminiUsage) -> Self {
        let replied = [usage.candidates_token_count, usage.thoughts_token_count];
        let output_tokens = replied
            .iter()
            .any(Option::is_some)
            .then(|| replied.iter().flatten().fold(0_u64, |sum, part| sum.saturating_add(*part)));
        Self {
            input_tokens: usage.prompt_token_count,
            output_tokens,
            input_tokens_details: Some(InputDetails {
                cached_tokens: usage.cached_content_token_count,
            }),
            ..Self::default()
        }
    }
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
        if !USAGE_FIELDS.iter().any(|field| contains(&line, field)) {
            return;
        }
        let payload = match line.split_at_checked(STREAM_DATA_PREFIX.len()) {
            Some((STREAM_DATA_PREFIX, data)) => data,
            _ => line.as_slice(),
        };
        match serde_json::from_slice::<Reply>(payload) {
            Ok(reply) => {
                let started = reply.message.and_then(|message| message.usage);
                let last = reply
                    .response
                    .and_then(|response| response.usage)
                    .or(reply.usage)
                    .or(reply.usage_metadata.map(Usage::from));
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
