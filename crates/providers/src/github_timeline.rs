use shared_errors::{Error, Result};
use shared_types::provider::{
    ProviderActorKind, ProviderPullRequestEvent, ProviderPullRequestEventKind,
};

use crate::contract::capability::{Capability, CapabilityOutcome};
use crate::contract::identity::{RemoteRepositoryId, RepositoryIdentity};
use crate::contract::sync::checked_pr_number;
use crate::github::{GHOST_LOGIN, GithubAdapter};
use crate::github_graphql::{
    PullRequestForcePushes, PullRequestTimeline, pull_request_force_pushes as force_pushes,
    pull_request_timeline as timeline,
};
use crate::pull_request_events::{DatedEvent, MAX_PULL_REQUEST_EVENTS, finish};
use crate::transport::GitHubPullRequestTimelineRequest;
use crate::wire;

const UNSUPPORTED_CLOUD_ORIGIN: &str = "custom GitHub origin is not supported for the timeline";
const REPOSITORY_IDENTITY_CHANGED: &str = "pull request timeline repository identity changed";
const FORCE_PUSH_EVENT_WINDOW: usize = 50;
const TIMELINE_ITEM_LIMIT: usize = MAX_PULL_REQUEST_EVENTS - 1;

type Actor = (String, Option<ProviderActorKind>);

macro_rules! actor {
    ($value:expr, $module:ident, $on:ident) => {
        match $value {
            Some(actor) => {
                let kind = match actor.on {
                    $module::$on::User => Some(ProviderActorKind::User),
                    $module::$on::Bot => Some(ProviderActorKind::Bot),
                    $module::$on::Mannequin => Some(ProviderActorKind::Mannequin),
                    $module::$on::Organization | $module::$on::EnterpriseUserAccount => None,
                };
                (actor.login, kind)
            }
            None => ghost(),
        }
    };
}

fn ghost() -> Actor {
    (GHOST_LOGIN.to_owned(), Some(ProviderActorKind::Deleted))
}

fn dated(kind: ProviderPullRequestEventKind, actor: Actor, at: &str) -> Result<Option<DatedEvent>> {
    DatedEvent::new(kind, &actor.0, actor.1, at).map(Some)
}

fn item_event(
    item: timeline::PullRequestTimelineRepositoryPullRequestTimelineItemsNodes,
) -> Result<Option<DatedEvent>> {
    use timeline::PullRequestTimelineRepositoryPullRequestTimelineItemsNodes as Item;
    match item {
        Item::PullRequestCommit(node) => {
            let Some(user) = node.commit.author.and_then(|author| author.user) else {
                return Ok(None);
            };
            dated(
                ProviderPullRequestEventKind::CommitsPushed,
                (user.login, Some(ProviderActorKind::User)),
                &node.commit.committed_date,
            )
        }
        Item::ReviewRequestedEvent(node) => dated(
            ProviderPullRequestEventKind::ReviewRequested,
            actor!(
                node.actor,
                timeline,
                PullRequestTimelineRepositoryPullRequestTimelineItemsNodesOnReviewRequestedEventActorOn
            ),
            &node.created_at,
        ),
        Item::PullRequestReview(node) => {
            let Some(submitted_at) = node.submitted_at else {
                return Ok(None);
            };
            dated(
                ProviderPullRequestEventKind::Reviewed,
                actor!(
                    node.author,
                    timeline,
                    PullRequestTimelineRepositoryPullRequestTimelineItemsNodesOnPullRequestReviewAuthorOn
                ),
                &submitted_at,
            )
        }
        Item::LabeledEvent(node) => dated(
            ProviderPullRequestEventKind::Labeled,
            actor!(
                node.actor,
                timeline,
                PullRequestTimelineRepositoryPullRequestTimelineItemsNodesOnLabeledEventActorOn
            ),
            &node.created_at,
        ),
        _ => Ok(None),
    }
}

impl GithubAdapter {
    pub async fn pull_request_events(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
    ) -> Result<CapabilityOutcome<Vec<ProviderPullRequestEvent>>> {
        if !self.cloud_change_request_sync_available(UNSUPPORTED_CLOUD_ORIGIN)? {
            return Ok(CapabilityOutcome::unavailable(Capability::ChangeRequestSync));
        }
        if repository.scope() != self.scope() {
            return Err(wire::rejected("repository account scope"));
        }
        let (owner, name) = repository.locator().require_flat()?;
        let request = GitHubPullRequestTimelineRequest::new(owner, name, number)?;
        let data = self
            .client()
            .execute_github_query::<PullRequestTimeline>(request.variables(TIMELINE_ITEM_LIMIT)?)
            .await?;
        let remote = data.repository.ok_or_else(|| wire::rejected("repository"))?;
        let database_id = remote.database_id.ok_or_else(|| wire::rejected("databaseId"))?;
        let database_id = u64::try_from(database_id).map_err(|_| wire::rejected("databaseId"))?;
        if RemoteRepositoryId::from_number(database_id) != *repository.remote_id() {
            return Err(Error::Validation { reason: REPOSITORY_IDENTITY_CHANGED.to_owned() });
        }
        let pull_request = remote.pull_request.ok_or_else(|| wire::rejected("pullRequest"))?;
        let found = u64::try_from(pull_request.number).map_err(|_| wire::rejected("number"))?;
        if u64::from(checked_pr_number(found)?) != number {
            return Err(wire::rejected("pullRequest.number"));
        }
        let author =
            actor!(pull_request.author, timeline, PullRequestTimelineRepositoryPullRequestAuthorOn);
        let mut events = vec![DatedEvent::new(
            ProviderPullRequestEventKind::Opened,
            &author.0,
            author.1,
            &pull_request.created_at,
        )?];
        let nodes = pull_request
            .timeline_items
            .nodes
            .ok_or_else(|| wire::rejected("timelineItems.nodes"))?;
        for node in nodes {
            let item = node.ok_or_else(|| wire::rejected("timelineItems.nodes"))?;
            events.extend(item_event(item)?);
        }
        Ok(CapabilityOutcome::Available(finish(events)))
    }
}

impl GithubAdapter {
    pub async fn force_pushed_over(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        previous_head: &str,
    ) -> Result<bool> {
        if !self.cloud_change_request_sync_available(UNSUPPORTED_CLOUD_ORIGIN)? {
            return Ok(false);
        }
        if repository.scope() != self.scope() {
            return Err(wire::rejected("repository account scope"));
        }
        let (owner, name) = repository.locator().require_flat()?;
        let request = GitHubPullRequestTimelineRequest::new(owner, name, number)?;
        let data = self
            .client()
            .execute_github_query::<PullRequestForcePushes>(
                request.force_push_variables(FORCE_PUSH_EVENT_WINDOW)?,
            )
            .await?;
        let remote = data.repository.ok_or_else(|| wire::rejected("repository"))?;
        let database_id = remote.database_id.ok_or_else(|| wire::rejected("databaseId"))?;
        let database_id = u64::try_from(database_id).map_err(|_| wire::rejected("databaseId"))?;
        if RemoteRepositoryId::from_number(database_id) != *repository.remote_id() {
            return Err(Error::Validation { reason: REPOSITORY_IDENTITY_CHANGED.to_owned() });
        }
        let pull_request = remote.pull_request.ok_or_else(|| wire::rejected("pullRequest"))?;
        let nodes = pull_request
            .timeline_items
            .nodes
            .ok_or_else(|| wire::rejected("timelineItems.nodes"))?;
        let mut forced = false;
        for node in nodes {
            let item = node.ok_or_else(|| wire::rejected("timelineItems.nodes"))?;
            if let force_pushes::PullRequestForcePushesRepositoryPullRequestTimelineItemsNodes::HeadRefForcePushedEvent(event) = item
                && event.before_commit.is_none_or(|commit| commit.oid == previous_head)
            {
                forced = true;
            }
        }
        Ok(forced)
    }
}
