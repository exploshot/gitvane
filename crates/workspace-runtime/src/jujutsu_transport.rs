use std::iter;
use std::path::Path;

use engine_git::{CredentialSource, GitEnvironmentPolicy, TransportCheckpointPhase};
use engine_jujutsu::{
    Checkpoint, JujutsuChange, JujutsuExchange, JujutsuLease, JujutsuRepository, JujutsuRewrite,
};
use shared_errors::Error;
use shared_types::{
    CommitIdentity, FetchRequest, PullOutcome, PullPolicy, PullRefusalReason, PullRequest,
    PullStatus, PushOutcome, PushWarning,
};

use crate::jujutsu::{
    LOCAL_BRANCHES, REMOTE_BRANCHES, branches, colocated, execution, path_of, with_own_head,
};
use crate::repository_scope::RepositoryAdmission;
use crate::transport::{LazyPublication, TransportOperation, TransportResult};

const PARENT: &str = "@-";

pub(crate) enum Prepared {
    Answered(TransportResult),
    Dispatched(TransportOperation, Exchange),
}

pub(crate) enum Exchange {
    Apart,
    Fetched,
    Pushed { remote: String, name: String },
    Deleted { remote: String, name: String },
    Pulled(Pull),
}

struct Diverged {
    own: Option<String>,
    moved_from: Option<String>,
}

pub(crate) struct Pull {
    name: String,
    remote: String,
    before: Option<String>,
    published: Option<String>,
    expected: Option<String>,
    policy: PullPolicy,
    identity: Option<CommitIdentity>,
}

pub(crate) fn prepared(
    admission: &RepositoryAdmission,
    operation: TransportOperation,
    environment: GitEnvironmentPolicy,
    credentials: &dyn CredentialSource,
    publication: LazyPublication<'_>,
    checkpoint: &dyn Fn(TransportCheckpointPhase) -> Result<(), Error>,
) -> Result<Prepared, Error> {
    match admission.require_without_jujutsu() {
        Ok(()) => return Ok(Prepared::Dispatched(operation, Exchange::Apart)),
        Err(Error::JujutsuRepository) => {}
        Err(error) => return Err(error),
    }
    let root = admission.canonical();
    let pulls = matches!(
        operation,
        TransportOperation::Pull { .. } | TransportOperation::PullAbortingConflicts { .. }
    );
    if !pulls && !operation.keeps_jujutsu_state()? {
        return Err(Error::JujutsuRepository);
    }
    if !follows_git(root)? {
        return if pulls {
            Err(Error::JujutsuRepository)
        } else {
            Ok(Prepared::Dispatched(operation, Exchange::Apart))
        };
    }
    let (operation, exchange) = match operation {
        TransportOperation::Pull { request }
        | TransportOperation::PullAbortingConflicts { request } => {
            return pull(root, &request, environment);
        }
        TransportOperation::Push { request } => {
            let (remote, name) = (&request.remote_name, &request.branch_name);
            expected_before_push(root, publication, [name, remote, name])?;
            let exchange = pushed(remote, name);
            (TransportOperation::Push { request }, exchange)
        }
        TransportOperation::PushRefspec { mut request } => {
            let (remote, destination) = (&request.remote_name, &request.destination_branch);
            let names = [request.source_branch.as_str(), remote, destination];
            let lease = expected_before_push(root, publication, names)?;
            let exchange = pushed(remote, destination);
            if request.expected_remote_oid.is_none()
                && let Some(lease) = lease
                && (lease.default_branch_known
                    || engine_git::with_repository_binding(root, admission.metadata(), || {
                        with_own_head(root, || {
                            engine_git::pushes_to_default_branch(
                                path_of(root)?,
                                &request,
                                credentials,
                                checkpoint,
                                environment,
                            )
                        })
                    })? == Some(false))
            {
                request.expected_local_oid.get_or_insert(lease.tip);
                request.expected_remote_oid = Some(lease.expected);
            }
            (TransportOperation::PushRefspec { request }, exchange)
        }
        TransportOperation::DeleteRemoteBranch { request } => {
            let (remote, name) = (request.remote_name.clone(), request.branch_name.clone());
            let exchange = Exchange::Deleted { remote, name };
            (TransportOperation::DeleteRemoteBranch { request }, exchange)
        }
        operation @ (TransportOperation::Fetch { .. } | TransportOperation::Unshallow { .. }) => {
            (operation, Exchange::Fetched)
        }
        operation => (operation, Exchange::Apart),
    };
    Ok(Prepared::Dispatched(operation, exchange))
}

impl Exchange {
    pub(crate) fn settled(
        self,
        root: &Path,
        mut result: TransportResult,
        checkpoint: &dyn Fn(TransportCheckpointPhase) -> Result<(), Error>,
    ) -> Result<TransportResult, Error> {
        let follow = |exchange: JujutsuExchange<'_>| {
            checkpoint(TransportCheckpointPhase::FetchBeforeTipUpdate)?;
            JujutsuRepository::open_to_write(root, None)?.exchange_references(exchange)
        };
        match self {
            Self::Apart => {}
            Self::Fetched => {
                if !matches!(&result, TransportResult::Fetch(fetched) if fetched.updates.is_empty())
                {
                    let (_, unexported) = follow(JujutsuExchange::Everything)?;
                    if let TransportResult::Fetch(fetched) = &mut result {
                        fetched.not_in_git = unexported;
                    }
                }
            }
            Self::Pushed { remote, name } => {
                let followed = follow(JujutsuExchange::Joined { remote: &remote, name: &name });
                let warning = match followed {
                    Ok((_, branches)) => not_in_git(branches),
                    Err(error) => {
                        tracing::warn!(%error, "the pushed branch is not recorded in Jujutsu");
                        Some(PushWarning::TrackingRefStale)
                    }
                };
                if let TransportResult::Push(PushOutcome { warnings, .. })
                | TransportResult::PushRefspec(PushOutcome { warnings, .. }) = &mut result
                {
                    warnings.extend(warning);
                }
            }
            Self::Deleted { remote, name } => {
                let released = JujutsuExchange::Released { remote: &remote, name: &name };
                let (_, branches) = follow(released)?;
                if let TransportResult::DeleteRemoteBranch(deleted) = &mut result {
                    deleted.warnings.extend(not_in_git(branches));
                }
            }
            Self::Pulled(pull) => {
                let joined = JujutsuExchange::Joined { remote: &pull.remote, name: &pull.name };
                let (repository, not_in_git) = follow(joined)?;
                let checkpoint = || checkpoint(TransportCheckpointPhase::BeforeDispatch);
                let mut outcome = pull.finished(root, &repository, &checkpoint)?;
                if outcome.status != PullStatus::Rebased {
                    outcome.not_in_git = not_in_git;
                }
                result = TransportResult::Pull(outcome);
            }
        }
        Ok(result)
    }
}

impl Pull {
    fn finished(
        self,
        root: &Path,
        repository: &JujutsuRepository,
        checkpoint: Checkpoint<'_>,
    ) -> Result<PullOutcome, Error> {
        let references = repository.references(checkpoint)?;
        let named = |name: &str| {
            references.iter().map(|found| &found.branch).find(|branch| branch.full_name == name)
        };
        let own = format!("{LOCAL_BRANCHES}{}", self.name);
        let held = references.iter().find(|found| found.branch.full_name == own);
        let own = named(&own);
        let upstream = format!("{REMOTE_BRANCHES}{}/{}", self.remote, self.name);
        let theirs = named(&upstream);
        let mut outcome = PullOutcome {
            remote_name: Some(self.remote.clone()),
            upstream_ref: Some(upstream.clone()),
            previous_oid: self.before.clone(),
            target_oid: theirs.map(|branch| branch.target_sha.clone()),
            head_oid: self.before.clone(),
            status: PullStatus::UpToDate,
            ..unstarted(Some(self.name.clone()))
        };
        let (Some(own), Some(theirs)) = (own, theirs) else {
            return Ok(refused(outcome, PullRefusalReason::UpstreamGone));
        };
        if self.expected.as_ref().is_some_and(|expected| *expected != theirs.target_sha) {
            return Ok(refused(outcome, PullRefusalReason::RemoteChanged));
        }
        let line = held.filter(|held| held.branch.conflicted).and_then(|held| {
            let mut targets = iter::once(&held.branch.target_sha).chain(&held.other_targets);
            targets.find(|target| **target != theirs.target_sha).cloned()
        });
        let diverged = Diverged {
            own: line.or_else(|| self.before.clone()),
            moved_from: held.and_then(|held| held.moved_from.clone()),
        };
        let followed = own.upstream.as_deref().is_some_and(|followed| {
            upstream.strip_prefix(REMOTE_BRANCHES).is_some_and(|upstream| upstream == followed)
        });
        let contained =
            !own.conflicted && repository.is_ancestor(&theirs.target_sha, &own.target_sha)?;
        if followed
            && !own.conflicted
            && !contained
            && self.published.as_ref() == Some(&theirs.target_sha)
        {
            return Ok(outcome);
        }
        if !contained {
            return self.rebased(outcome, root, repository, diverged, checkpoint);
        }
        outcome.head_oid = Some(own.target_sha.clone());
        if repository.is_ancestor(&own.target_sha, PARENT)? {
            return Ok(outcome);
        }
        if !repository.is_ancestor(PARENT, &own.target_sha)? {
            return self.rebased(outcome, root, repository, diverged, checkpoint);
        }
        if !repository.status(checkpoint)?.status.entries.is_empty() {
            return Ok(refused(outcome, PullRefusalReason::DirtyWorktree));
        }
        let new = JujutsuChange::New { revision: own.target_sha.clone(), bookmark: None };
        JujutsuRepository::open_to_write(root, self.identity.as_ref())?.change(&new, checkpoint)?;
        outcome.status = PullStatus::FastForwarded;
        Ok(outcome)
    }

    fn rebased(
        &self,
        outcome: PullOutcome,
        root: &Path,
        repository: &JujutsuRepository,
        diverged: Diverged,
        checkpoint: Checkpoint<'_>,
    ) -> Result<PullOutcome, Error> {
        let (PullPolicy::Rebase, Some(before), Some(theirs)) =
            (self.policy, &diverged.own, &outcome.target_oid)
        else {
            return Ok(refused(outcome, PullRefusalReason::Diverged));
        };
        let above = repository.is_ancestor(before, PARENT)?;
        let head = if above { repository.revision(PARENT)?.commit.sha } else { before.clone() };
        let base = match diverged.moved_from.as_ref().or(self.published.as_ref()) {
            Some(base) => base,
            None => theirs,
        };
        let mut own = None;
        if !repository.is_ancestor(&head, base)? {
            if base != theirs && !repository.is_ancestor(base, &head)? {
                return Ok(refused(outcome, PullRefusalReason::Diverged));
            }
            let mut plan = engine_git::build_rebase_plan(path_of(root)?, base, &head)?;
            let mut shared = 0;
            for (index, step) in plan.steps.iter().enumerate() {
                if repository.is_ancestor(&step.commit_oid, theirs)? {
                    shared = index + 1;
                }
            }
            if let Some(last) = plan.steps.drain(..shared).next_back() {
                plan.upstream_oid = last.commit_oid;
            }
            own = (!plan.steps.is_empty()).then_some(plan);
        }
        let bookmark = Some(self.name.clone());
        let change = if let Some(plan) = own {
            let onto = Some(theirs.clone());
            JujutsuChange::Rewrite(JujutsuRewrite::Rebase { plan, onto, bookmark })
        } else {
            if !repository.is_ancestor(PARENT, base)? && !repository.is_ancestor(PARENT, theirs)? {
                return Ok(refused(outcome, PullRefusalReason::Diverged));
            }
            if !repository.status(checkpoint)?.status.entries.is_empty() {
                return Ok(refused(outcome, PullRefusalReason::DirtyWorktree));
            }
            JujutsuChange::New { revision: theirs.clone(), bookmark }
        };
        let changed = JujutsuRepository::open_to_write(root, self.identity.as_ref())?
            .change(&change, checkpoint)?;
        let (head, rebase) = match &change {
            JujutsuChange::New { revision, .. } => (revision.clone(), None),
            change => (changed.commit.clone(), Some(execution(change, &changed)?)),
        };
        Ok(PullOutcome {
            head_oid: Some(head),
            status: PullStatus::Rebased,
            rebase,
            not_in_git: changed.unexported,
            ..outcome
        })
    }
}

fn not_in_git(branches: Vec<String>) -> Option<PushWarning> {
    (!branches.is_empty()).then_some(PushWarning::BranchesNotInGit { branches })
}

fn follows_git(root: &Path) -> Result<bool, Error> {
    let opened = colocated(root).and_then(|found| match found {
        Some(_) => JujutsuRepository::open_to_write(root, None).map(|_| true),
        None => Ok(false),
    });
    match opened {
        Err(error @ Error::Jujutsu { .. }) => {
            tracing::warn!(%error, "the Jujutsu store does not follow this transport");
            Ok(false)
        }
        opened => opened,
    }
}

fn pushed(remote: &str, destination: &str) -> Exchange {
    Exchange::Pushed {
        remote: remote.to_owned(),
        name: destination.trim_start_matches(LOCAL_BRANCHES).to_owned(),
    }
}

fn expected_before_push(
    root: &Path,
    publication: LazyPublication<'_>,
    [source, remote, destination]: [&str; 3],
) -> Result<Option<JujutsuLease>, Error> {
    publication.enter_for(TransportCheckpointPhase::PushBeforeUpload)?;
    let expected = JujutsuRepository::open_to_write(root, None)
        .and_then(|repository| repository.exchange_references(JujutsuExchange::Everything))
        .and_then(|(repository, _)| repository.expected_before_push(source, remote, destination));
    publication.finish()?;
    expected
}

fn pull(
    root: &Path,
    request: &PullRequest,
    environment: GitEnvironmentPolicy,
) -> Result<Prepared, Error> {
    let path = path_of(root)?;
    let repository = colocated(root)?.ok_or(Error::JujutsuRepository)?;
    let answered = |name: Option<String>, reason| {
        Ok(Prepared::Answered(TransportResult::Pull(refused(unstarted(name), reason))))
    };
    let Some(name) = repository.current_bookmark()? else {
        return answered(None, PullRefusalReason::DetachedHead);
    };
    if request.expected_branch.as_ref().is_some_and(|expected| *expected != name) {
        return answered(Some(name), PullRefusalReason::HeadChanged);
    }
    let checkpoint = || Ok(());
    let branches = branches(&repository, path, &checkpoint)?;
    let full_name = format!("{LOCAL_BRANCHES}{name}");
    let own = branches.iter().find(|branch| branch.full_name == full_name);
    let before = own.map(|branch| branch.target_sha.clone());
    let remote = match &request.target {
        Some(target) => (target.branch_name == name).then(|| target.remote_name.clone()),
        None => own
            .and_then(|branch| branch.upstream.as_ref())
            .and_then(|upstream| upstream.strip_suffix(&format!("/{name}")).map(str::to_owned)),
    };
    let Some(remote) = remote else {
        return answered(Some(name), PullRefusalReason::MissingUpstream);
    };
    let upstream = format!("{REMOTE_BRANCHES}{remote}/{name}");
    let published = repository
        .references(&checkpoint)?
        .into_iter()
        .find(|found| found.branch.full_name == upstream)
        .map(|found| found.branch.target_sha);
    let refspecs = engine_git::configured_fetch_refspecs(path, &remote, environment)?;
    let fetch = TransportOperation::Fetch {
        request: FetchRequest {
            remote_name: remote.clone(),
            refspecs,
            prune: false,
            download_tags: true,
        },
    };
    if !fetch.keeps_jujutsu_state()? {
        return Err(Error::JujutsuRepository);
    }
    let expected = request.target.as_ref().map(|target| target.expected_oid.clone());
    let policy = request.policy;
    let identity = engine_git::get_commit_identity(path, environment)?;
    Ok(Prepared::Dispatched(
        fetch,
        Exchange::Pulled(Pull { name, remote, before, published, expected, policy, identity }),
    ))
}

fn unstarted(branch_name: Option<String>) -> PullOutcome {
    PullOutcome {
        local_changes: None,
        branch_name,
        remote_name: None,
        upstream_ref: None,
        previous_oid: None,
        target_oid: None,
        head_oid: None,
        status: PullStatus::Refused,
        refusal_reason: None,
        rebase: None,
        not_in_git: Vec::new(),
    }
}

fn refused(outcome: PullOutcome, reason: PullRefusalReason) -> PullOutcome {
    PullOutcome { status: PullStatus::Refused, refusal_reason: Some(reason), ..outcome }
}
