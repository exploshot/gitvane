use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::Deserialize;
use shared_errors::{AgentRunError, Error, Result};
use shared_types::account_registry::RunSpendingLimit;

const MICRO_USD_PER_CENT: u64 = 10_000;
const MICRO_USD_PER_USD: f64 = 1_000_000.0;
const UNITS_PER_TOKEN: u64 = 10;
const UNITS_PER_CACHED_TOKEN: u64 = 1;
const UNREPORTED_REQUEST_USD_CENTS: u64 = 5;
const UNREPORTED_REQUEST_TOKENS: u64 = 10_000;
const MAX_REPLY_LINE_BYTES: usize = 4 * 1024 * 1024;
const STREAM_DATA_PREFIX: &[u8] = b"data:";
const USAGE_FIELD: &[u8] = b"\"usage\"";

fn units(limit: RunSpendingLimit) -> u64 {
    match limit {
        RunSpendingLimit::UsdCents(cents) => cents.saturating_mul(MICRO_USD_PER_CENT),
        RunSpendingLimit::Tokens(tokens) => tokens.saturating_mul(UNITS_PER_TOKEN),
    }
}

pub struct RunSpendMeter {
    limit: RunSpendingLimit,
    used: AtomicU64,
}

impl RunSpendMeter {
    pub fn new(limit: RunSpendingLimit) -> Self {
        Self { limit, used: AtomicU64::new(0) }
    }

    pub(crate) fn begin(self: Arc<Self>) -> Result<SpendReservation> {
        let limit = units(self.limit);
        let unreported = match self.limit {
            RunSpendingLimit::UsdCents(_) => {
                RunSpendingLimit::UsdCents(UNREPORTED_REQUEST_USD_CENTS)
            }
            RunSpendingLimit::Tokens(_) => RunSpendingLimit::Tokens(UNREPORTED_REQUEST_TOKENS),
        };
        let reserved = units(unreported).min(limit);
        self.used
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |used| {
                (used < limit).then(|| used.saturating_add(reserved))
            })
            .map_err(|_| Error::AgentRun { reason: AgentRunError::SpendingLimitReached })?;
        Ok(SpendReservation {
            meter: self,
            reserved,
            usage: Usage::default(),
            reported: false,
            completed: false,
            waived: false,
            line: Some(Vec::new()),
        })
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
    line: Option<Vec<u8>>,
}

impl SpendReservation {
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

    pub(crate) fn complete(&mut self) {
        self.read_line();
        self.completed = true;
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
        match self.usage.units(self.meter.limit) {
            Some(seen) if self.reported && self.completed => seen,
            Some(seen) => seen.max(self.reserved),
            None => self.reserved,
        }
    }
}

impl Drop for SpendReservation {
    fn drop(&mut self) {
        let charge = self.charge().min(units(self.meter.limit));
        self.meter.used.fetch_add(charge, Ordering::AcqRel);
        self.meter.used.fetch_sub(self.reserved, Ordering::AcqRel);
    }
}
