use shared_errors::{DispatchPhase, Result};
use shared_types::provider::{
    ProviderMergeMethod as Method, ProviderMergeMode as Mode, ProviderMergeOptions,
    ProviderPullRequestAction as Action,
};
use text_sources::copy;

use crate::contract::{
    dto::{MergeQueueStanding, WriteOutcome},
    identity::RepositoryIdentity,
    sync::checked_pr_number,
};
use crate::github::GithubAdapter;
use crate::github_graphql::{
    DequeuePullRequest, DisablePullRequestAutoMerge, EnablePullRequestAutoMerge,
    EnqueuePullRequest, PullRequestMergeOptions, PullRequestQueueStanding,
    dequeue_pull_request as dequeue, disable_pull_request_auto_merge as disable,
    enable_pull_request_auto_merge as enable, enqueue_pull_request as enqueue,
    pull_request_merge_options as options, pull_request_queue_standing as standing,
};
use crate::github_mutations::node_id;
use crate::wire;
use options::{
    MergeStateStatus, MergeableState, PullRequestAllowedMergeMethods as Allowed,
    PullRequestMergeOptionsRepository as Repo,
    PullRequestMergeOptionsRepositoryPullRequest as Pull,
    PullRequestMergeOptionsRepositoryPullRequestBaseRefRulesNodesParameters as Parameters,
    PullRequestState, RepositoryPermission, RepositoryRuleType,
};

const REMOVED_BY_MERGE: &str = "merged";

const RECEIPT_MISMATCH: &str = "merge action receipt";
const INCOMPLETE_RULES: &str = "incomplete branch rules";
const MERGEABLE_CHECK_ATTEMPTS: u32 = 4;
const MERGEABLE_CHECK_DELAY: std::time::Duration = std::time::Duration::from_secs(1);

struct MergeTarget {
    id: String,
    options: ProviderMergeOptions,
}

fn merge_options(repo: &Repo, pull: &Pull) -> Result<ProviderMergeOptions> {
    let blocked = ProviderMergeOptions {
        mode: Mode::Blocked,
        methods: Vec::new(),
        admin_direct: false,
        ..Default::default()
    };
    if !matches!(pull.state, PullRequestState::OPEN) {
        return Ok(blocked);
    }
    let can_write = matches!(
        repo.viewer_permission,
        Some(
            RepositoryPermission::ADMIN
                | RepositoryPermission::MAINTAIN
                | RepositoryPermission::WRITE
        )
    );
    if pull.is_in_merge_queue {
        let mode = if can_write { Mode::Dequeue } else { Mode::Blocked };
        return Ok(ProviderMergeOptions {
            mode,
            methods: Vec::new(),
            admin_direct: false,
            ..Default::default()
        });
    }
    if pull.auto_merge_request.is_some() {
        let mode =
            if pull.viewer_can_disable_auto_merge { Mode::DisableAuto } else { Mode::Blocked };
        return Ok(ProviderMergeOptions {
            mode,
            methods: Vec::new(),
            admin_direct: false,
            ..Default::default()
        });
    }
    if !can_write || pull.is_draft || !matches!(pull.mergeable, MergeableState::MERGEABLE) {
        return Ok(blocked);
    }
    let Some(base) = &pull.base_ref else {
        return Ok(blocked);
    };
    let mut queue = pull.is_merge_queue_enabled;
    let mut merge = repo.merge_commit_allowed
        && !base.ref_update_rule.as_ref().is_some_and(|rule| rule.requires_linear_history);
    let mut squash = repo.squash_merge_allowed;
    let mut rebase = repo.rebase_merge_allowed;
    {
        let rules = base.rules.as_ref().ok_or_else(|| wire::rejected(INCOMPLETE_RULES))?;
        if rules.page_info.has_next_page {
            return Err(wire::rejected(INCOMPLETE_RULES));
        }
        let nodes = rules.nodes.as_ref().ok_or_else(|| wire::rejected(INCOMPLETE_RULES))?;
        for rule in nodes {
            let rule = rule.as_ref().ok_or_else(|| wire::rejected(INCOMPLETE_RULES))?;
            match rule.kind {
                RepositoryRuleType::MERGE_QUEUE => queue = true,
                RepositoryRuleType::REQUIRED_LINEAR_HISTORY => merge = false,
                RepositoryRuleType::PULL_REQUEST => {
                    let Some(Parameters::PullRequestParameters(params)) = &rule.parameters else {
                        return Err(wire::rejected(INCOMPLETE_RULES));
                    };
                    if let Some(allowed) = &params.allowed_merge_methods {
                        merge &= allowed.iter().any(|method| matches!(method, Allowed::MERGE));
                        squash &= allowed.iter().any(|method| matches!(method, Allowed::SQUASH));
                        rebase &= allowed.iter().any(|method| matches!(method, Allowed::REBASE));
                    }
                }
                _ => {}
            }
        }
    }
    let mut methods = Vec::new();
    if merge {
        methods.push(Method::Merge);
    }
    if squash {
        methods.push(Method::Squash);
    }
    if rebase {
        methods.push(Method::Rebase);
    }
    if !queue && methods.is_empty() {
        return Ok(blocked);
    }
    let admin_direct = matches!(pull.merge_state_status, MergeStateStatus::BLOCKED)
        && pull.viewer_can_merge_as_admin
        && !methods.is_empty();
    let mode = match pull.merge_state_status {
        MergeStateStatus::CLEAN | MergeStateStatus::HAS_HOOKS | MergeStateStatus::UNSTABLE => {
            if queue {
                return Ok(ProviderMergeOptions {
                    mode: Mode::Enqueue,
                    methods: Vec::new(),
                    admin_direct: false,
                    ..Default::default()
                });
            }
            Mode::Direct
        }
        MergeStateStatus::BLOCKED | MergeStateStatus::BEHIND
            if repo.auto_merge_allowed && pull.viewer_can_enable_auto_merge =>
        {
            if queue {
                return Ok(ProviderMergeOptions {
                    mode: Mode::EnableAutoQueue,
                    methods: if admin_direct { methods } else { Vec::new() },
                    admin_direct,
                    ..Default::default()
                });
            }
            Mode::EnableAuto
        }
        _ => Mode::Blocked,
    };
    if mode == Mode::Blocked && !admin_direct {
        return Ok(blocked);
    }
    Ok(ProviderMergeOptions { mode, methods, admin_direct, ..Default::default() })
}

impl GithubAdapter {
    async fn merge_target(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        expected_head: &str,
    ) -> Result<MergeTarget> {
        if repository.scope() != self.scope() {
            return Err(wire::rejected("repository account scope"));
        }
        let expected_head = wire::commit_oid(expected_head, "expected_head")?;
        let (owner, name) = repository.locator().require_flat()?;
        let number = i64::from(checked_pr_number(number)?);
        let mut attempt = 1;
        loop {
            let data = self
                .client()
                .execute_github_query::<PullRequestMergeOptions>(options::Variables {
                    owner: owner.to_owned(),
                    name: name.to_owned(),
                    number,
                })
                .await?;
            let viewer =
                data.viewer.database_id.ok_or_else(|| wire::rejected("viewer.databaseId"))?;
            if viewer <= 0 || viewer.to_string() != self.scope().account().as_str() {
                return Err(wire::rejected("authenticated viewer"));
            }
            let repo = data.repository.ok_or_else(|| wire::rejected("repository"))?;
            let database_id = repo.database_id.ok_or_else(|| wire::rejected("databaseId"))?;
            if database_id <= 0 || database_id.to_string() != repository.remote_id().as_str() {
                return Err(wire::rejected("repository identity changed"));
            }
            let pull = repo.pull_request.as_ref().ok_or_else(|| wire::rejected("pullRequest"))?;
            if pull.number != number || pull.head_ref_oid != expected_head {
                return Err(wire::review_head_changed());
            }
            if matches!(pull.mergeable, MergeableState::UNKNOWN)
                && attempt < MERGEABLE_CHECK_ATTEMPTS
            {
                attempt += 1;
                tokio::time::sleep(MERGEABLE_CHECK_DELAY).await;
                continue;
            }
            return Ok(MergeTarget {
                id: node_id(&pull.id, "pullRequest.id")?,
                options: merge_options(&repo, pull)?,
            });
        }
    }

    pub async fn merge_options(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        expected_head: &str,
    ) -> Result<ProviderMergeOptions> {
        Ok(self.merge_target(repository, number, expected_head).await?.options)
    }

    pub async fn merge_queue_standing(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        expected_head: &str,
        base_branch: &str,
    ) -> Result<MergeQueueStanding> {
        use standing::PullRequestQueueStandingRepositoryPullRequestTimelineItemsNodes as Event;
        use standing::{MergeableState as Mergeable, StatusState};

        if repository.scope() != self.scope() {
            return Err(wire::rejected("repository account scope"));
        }
        let (owner, name) = repository.locator().require_flat()?;
        let data = self
            .client()
            .execute_github_query::<PullRequestQueueStanding>(standing::Variables {
                owner: owner.to_owned(),
                name: name.to_owned(),
                number: i64::from(checked_pr_number(number)?),
                branch: wire::ref_name(base_branch, "base_branch")?,
            })
            .await?;
        let repo = data.repository.ok_or_else(|| wire::rejected("repository"))?;
        let database_id = repo.database_id.ok_or_else(|| wire::rejected("databaseId"))?;
        if database_id.to_string() != repository.remote_id().as_str() {
            return Err(wire::rejected("repository identity changed"));
        }
        let pull = repo.pull_request.ok_or_else(|| wire::rejected("pullRequest"))?;
        if pull.head_ref_oid != expected_head {
            return Err(wire::review_head_changed());
        }
        if let Some(entry) = pull.merge_queue_entry {
            return Ok(MergeQueueStanding::Queued { position: entry.position });
        }
        if repo.merge_queue.is_none() {
            return Ok(match pull.merge_commit {
                Some(merge_commit) => {
                    MergeQueueStanding::MergedOutsideQueue { commit: merge_commit.oid }
                }
                None => MergeQueueStanding::NotRequired,
            });
        }
        if let Some(merge_commit) = pull.merge_commit {
            use standing::PullRequestQueueStandingRepositoryPullRequestQueueEventsNodes as Queue;
            let commit = merge_commit.oid;
            let events =
                pull.queue_events.nodes.ok_or_else(|| wire::rejected("queueEvents.nodes"))?;
            return Ok(match events.into_iter().flatten().last() {
                Some(Queue::AddedToMergeQueueEvent) => {
                    MergeQueueStanding::MergedUnsettled { commit }
                }
                Some(Queue::RemovedFromMergeQueueEvent(event))
                    if event.reason.as_deref() == Some(REMOVED_BY_MERGE) =>
                {
                    MergeQueueStanding::Merged { commit }
                }
                Some(Queue::RemovedFromMergeQueueEvent(event)) => {
                    MergeQueueStanding::MergedUnproven { commit, removal: event.reason }
                }
                _ => MergeQueueStanding::MergedUnproven { commit, removal: None },
            });
        }
        let events =
            pull.timeline_items.nodes.ok_or_else(|| wire::rejected("timelineItems.nodes"))?;
        if let Some(Event::RemovedFromMergeQueueEvent(event)) = events.into_iter().flatten().last()
        {
            return Ok(match event.reason.as_deref() {
                Some(REMOVED_BY_MERGE) => MergeQueueStanding::Merging,
                _ => MergeQueueStanding::Removed { reason: event.reason },
            });
        }
        if matches!(pull.mergeable, Mergeable::CONFLICTING) {
            return Ok(MergeQueueStanding::Conflicting);
        }
        let commits = pull.commits.nodes.ok_or_else(|| wire::rejected("commits.nodes"))?;
        let rollup =
            commits.into_iter().flatten().last().and_then(|node| node.commit.status_check_rollup);
        Ok(match rollup.map(|rollup| rollup.state) {
            Some(StatusState::PENDING | StatusState::EXPECTED) => MergeQueueStanding::ChecksPending,
            _ => MergeQueueStanding::Absent,
        })
    }

    pub(crate) async fn merge_action(
        &self,
        repository: &RepositoryIdentity,
        number: u64,
        expected_head: &str,
        action: &Action,
    ) -> Result<WriteOutcome<()>> {
        let MergeTarget { id, options } = self
            .merge_target(repository, number, expected_head)
            .await
            .map_err(|error| error.with_dispatch_phase(DispatchPhase::PreSend))?;
        let confirm = |actual_id: &str, head: &str, applied: bool| {
            if actual_id == id && head == expected_head && applied {
                Ok(())
            } else {
                Err(wire::rejected(RECEIPT_MISMATCH))
            }
        };
        match (options.mode, action) {
            (
                mode @ (Mode::EnableAuto | Mode::EnableAutoQueue),
                Action::EnableAutoMerge { method },
            ) if match method {
                Some(choice) => mode == Mode::EnableAuto && options.methods.contains(choice),
                None => mode == Mode::EnableAutoQueue,
            } =>
            {
                use enable::PullRequestMergeMethod as Choice;
                let merge_method = method.map(|method| match method {
                    Method::Merge => Choice::MERGE,
                    Method::Squash => Choice::SQUASH,
                    Method::Rebase => Choice::REBASE,
                });
                let variables = enable::Variables {
                    pull_request_id: id.clone(),
                    expected_head_oid: expected_head.to_owned(),
                    merge_method,
                };
                self.write_mutation::<EnablePullRequestAutoMerge, _>(variables, |data| {
                    let pull = data
                        .enable_pull_request_auto_merge
                        .as_ref()
                        .and_then(|result| result.pull_request.as_ref())
                        .ok_or_else(|| wire::rejected(RECEIPT_MISMATCH))?;
                    let applied = pull.auto_merge_request.as_ref().is_some_and(|auto| {
                        matches!(
                            (*method, &auto.merge_method),
                            (None, _)
                                | (Some(Method::Merge), Choice::MERGE)
                                | (Some(Method::Squash), Choice::SQUASH)
                                | (Some(Method::Rebase), Choice::REBASE)
                        )
                    });
                    confirm(&pull.id, &pull.head_ref_oid, applied)
                })
                .await
            }
            (Mode::DisableAuto, Action::DisableAutoMerge) => {
                let variables = disable::Variables { pull_request_id: id.clone() };
                self.write_mutation::<DisablePullRequestAutoMerge, _>(variables, |data| {
                    let pull = data
                        .disable_pull_request_auto_merge
                        .as_ref()
                        .and_then(|result| result.pull_request.as_ref())
                        .ok_or_else(|| wire::rejected(RECEIPT_MISMATCH))?;
                    confirm(
                        &pull.id,
                        &pull.head_ref_oid,
                        pull.auto_merge_request.is_none() && !pull.viewer_can_disable_auto_merge,
                    )
                })
                .await
            }
            (Mode::Enqueue, Action::Enqueue) => {
                let variables = enqueue::Variables {
                    pull_request_id: id.clone(),
                    expected_head_oid: expected_head.to_owned(),
                };
                self.write_mutation::<EnqueuePullRequest, _>(variables, |data| {
                    let pull = data
                        .enqueue_pull_request
                        .as_ref()
                        .and_then(|result| result.merge_queue_entry.as_ref())
                        .and_then(|entry| entry.pull_request.as_ref())
                        .ok_or_else(|| wire::rejected(RECEIPT_MISMATCH))?;
                    confirm(&pull.id, &pull.head_ref_oid, pull.is_in_merge_queue)
                })
                .await
            }
            (Mode::Dequeue, Action::Dequeue) => {
                let variables = dequeue::Variables { pull_request_id: id.clone() };
                self.write_mutation::<DequeuePullRequest, _>(variables, |data| {
                    let pull = data
                        .dequeue_pull_request
                        .as_ref()
                        .and_then(|result| result.merge_queue_entry.as_ref())
                        .and_then(|entry| entry.pull_request.as_ref())
                        .ok_or_else(|| wire::rejected(RECEIPT_MISMATCH))?;
                    confirm(&pull.id, &pull.head_ref_oid, !pull.is_in_merge_queue)
                })
                .await
            }
            _ => {
                Err(wire::invalid(copy::MERGE_UNAVAILABLE)
                    .with_dispatch_phase(DispatchPhase::PreSend))
            }
        }
    }
}
