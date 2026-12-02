use shared_errors::Result;
use shared_types::provider::{
    ProviderActor, ProviderActorKind, ProviderPullRequestEvent, ProviderPullRequestEventKind,
};

use crate::contract::time::Timestamp;
use crate::wire;

pub(crate) const MAX_PULL_REQUEST_EVENTS: usize = 100;
const EVENT_TIME_FIELD: &str = "event time";
const EVENT_ACTOR_FIELD: &str = "event actor";
const COMMIT_COUNT_FIELD: &str = "commits";

pub(crate) struct DatedEvent {
    at: Timestamp,
    event: ProviderPullRequestEvent,
}

impl DatedEvent {
    pub(crate) fn new(
        kind: ProviderPullRequestEventKind,
        login: &str,
        actor_kind: Option<ProviderActorKind>,
        at: &str,
    ) -> Result<Self> {
        let at = Timestamp::parse(at, EVENT_TIME_FIELD)?;
        let actor = ProviderActor {
            login: wire::bounded_text(login, EVENT_ACTOR_FIELD)?,
            kind: actor_kind,
        };
        Ok(Self { event: ProviderPullRequestEvent { kind, actor, at: at.as_str().to_owned() }, at })
    }
}

pub(crate) fn commit_count(raw: Option<u64>) -> Result<Option<u32>> {
    raw.map(|count| u32::try_from(count).map_err(|_| wire::rejected(COMMIT_COUNT_FIELD)))
        .transpose()
}

pub(crate) fn finish(mut dated: Vec<DatedEvent>) -> Vec<ProviderPullRequestEvent> {
    dated.sort_by(|left, right| left.at.cmp(&right.at));
    let mut events: Vec<ProviderPullRequestEvent> = Vec::new();
    for DatedEvent { event, .. } in dated {
        let continues_push = event.kind == ProviderPullRequestEventKind::CommitsPushed
            && events
                .last()
                .is_some_and(|last| last.kind == event.kind && last.actor == event.actor);
        if continues_push {
            events.pop();
        }
        events.push(event);
    }
    let excess = events.len().saturating_sub(MAX_PULL_REQUEST_EVENTS);
    events.split_off(excess)
}
