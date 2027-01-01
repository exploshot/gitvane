use super::*;
use crate::{GitEnvironmentPolicy, commit_writer::rewrite_commit};

const REBASE_AVAILABILITY_STEP: &str = "availability";
const SQUASH_MESSAGE_SEPARATOR: &str = "\n\n";
const SQUASH_SUBJECT_PREFIX: &str = "squash! ";
const LEGACY_SESSION_VERSION: u32 = 1;
const SESSION_VERSION_DETAIL: &str = "unsupported rebase session version";
const SESSION_REPOSITORY_DETAIL: &str = "rebase session belongs to another repository";
const SQUASH_POSITION_DETAIL: &str = "squash and fixup steps require a preceding applied commit";
const REWORD_MESSAGE_DETAIL: &str = "reword steps require a non-empty replacement message";
const UNEXPECTED_MESSAGE_DETAIL: &str = "only reword steps may include a replacement message";
const COMMIT_MESSAGE_DETAIL: &str = "a commit message must be valid UTF-8";
const APPLIED_STEP_COUNT_DETAIL: &str = "the applied rebase step count exceeds the supported range";
const NO_APPLIED_COMMITS: usize = 0;
const NEXT_RANGE_POSITION: usize = 1;

pub(super) fn validate_rebase_plan(
    repository: &Repository,
    plan: &RebasePlan,
) -> Result<Oid, Error> {
    if plan.steps.is_empty() {
        return Err(Error::RebasePlanEmpty);
    }

    let upstream = validated_oid(&plan.upstream_oid)?;
    let head = validated_oid(&plan.head_oid)?;
    let range = commit_range(repository, upstream, head, REBASE_PARSE_STEP)?;
    let range_by_oid: HashMap<Oid, Option<&str>> =
        range.iter().map(|commit| (commit.oid, commit.subject.as_deref())).collect();
    let mut seen_oids = HashSet::new();
    let mut applied_commit_count = NO_APPLIED_COMMITS;
    for step in &plan.steps {
        let oid = validated_oid(&step.commit_oid)?;
        let Some(source_subject) = range_by_oid.get(&oid) else {
            return Err(Error::RebasePlanCommitOutsideRange { oid: oid.to_string() });
        };
        if !seen_oids.insert(oid) {
            return Err(Error::RebasePlanDuplicateCommit { oid: oid.to_string() });
        }

        validate_step_message(step, *source_subject)?;
        if requires_source_message(step.action) {
            let commit = repository
                .find_commit(oid)
                .map_err(|err| rebase_git_error(REBASE_PARSE_STEP, err))?;
            commit_message(&commit, REBASE_PARSE_STEP)?;
        }
        if matches!(step.action, RebaseAction::Squash | RebaseAction::Fixup)
            && applied_commit_count == NO_APPLIED_COMMITS
        {
            return Err(rebase_error(REBASE_PARSE_STEP, SQUASH_POSITION_DETAIL));
        }
        if step.action != RebaseAction::Drop {
            applied_commit_count += NEXT_RANGE_POSITION;
        }
    }

    for commit in &range {
        if !seen_oids.contains(&commit.oid) {
            return Err(Error::RebasePlanMissingCommit { oid: commit.oid.to_string() });
        }
    }

    Ok(upstream)
}

pub fn rebase_availability(
    repo_path: &str,
    upstream_oid: &str,
    head_oid: &str,
) -> Result<RebaseAvailability, Error> {
    let repository = open_repository(repo_path)?;
    let upstream = validated_oid(upstream_oid)?;
    let head = validated_oid(head_oid)?;
    repository
        .find_commit(upstream)
        .map_err(|err| rebase_git_error(REBASE_AVAILABILITY_STEP, err))?;
    repository.find_commit(head).map_err(|err| rebase_git_error(REBASE_AVAILABILITY_STEP, err))?;
    repository
        .merge_base(head, upstream)
        .map_err(|err| rebase_git_error(REBASE_AVAILABILITY_STEP, err))?;
    let mut walk = crate::branch_containment::range_walk(
        &repository,
        head,
        &[upstream],
        &[],
        REBASE_AVAILABILITY_STEP,
    )?;
    walk.set_sorting(Sort::TOPOLOGICAL | Sort::REVERSE)
        .map_err(|err| rebase_git_error(REBASE_AVAILABILITY_STEP, err))?;
    for oid in walk {
        let oid = oid.map_err(|err| rebase_git_error(REBASE_AVAILABILITY_STEP, err))?;
        let commit = repository
            .find_commit(oid)
            .map_err(|err| rebase_git_error(REBASE_AVAILABILITY_STEP, err))?;
        if commit.parent_count() > MERGE_PARENT_THRESHOLD {
            return Ok(RebaseAvailability::BlockedByMergeCommit { merge_oid: oid.to_string() });
        }
    }
    Ok(RebaseAvailability::Available)
}

pub(super) fn commit_range(
    repository: &Repository,
    upstream: Oid,
    head: Oid,
    operation: &'static str,
) -> Result<Vec<RangeCommit>, Error> {
    repository.find_commit(upstream).map_err(|err| rebase_git_error(operation, err))?;
    repository.find_commit(head).map_err(|err| rebase_git_error(operation, err))?;
    repository.merge_base(head, upstream).map_err(|err| rebase_git_error(operation, err))?;

    let mut walk =
        crate::branch_containment::range_walk(repository, head, &[upstream], &[], operation)?;
    walk.set_sorting(Sort::TOPOLOGICAL | Sort::REVERSE)
        .map_err(|err| rebase_git_error(operation, err))?;
    let mut range = Vec::new();
    for oid in walk {
        let oid = oid.map_err(|err| rebase_git_error(operation, err))?;
        let commit = repository.find_commit(oid).map_err(|err| rebase_git_error(operation, err))?;
        if commit.parent_count() > MERGE_PARENT_THRESHOLD {
            return Err(Error::RebaseRangeContainsMerge { merge_oid: oid.to_string() });
        }
        let subject =
            commit.summary_bytes().map(|bytes| String::from_utf8_lossy(bytes).into_owned());
        let signature = commit.author();
        let author = String::from_utf8_lossy(signature.name_bytes()).into_owned();
        let timestamp = signature.when().seconds();
        let offset_minutes = signature.when().offset_minutes();
        range.push(RangeCommit { oid, subject, author, timestamp, offset_minutes });
    }
    if range.is_empty() {
        return Err(Error::RebaseRangeEmpty);
    }
    Ok(range)
}

pub(super) fn replay_plan(
    source: &Repository,
    repository: &Repository,
    environment: GitEnvironmentPolicy,
    session: &mut RebaseSession,
    policy: StructuralPolicy,
) -> Result<ReplayResult, ReplayFailure> {
    while session.next_step_index < session.plan.steps.len() {
        let step = session.plan.steps[session.next_step_index].clone();
        if step.action == RebaseAction::Drop {
            session.next_step_index += NEXT_RANGE_POSITION;
            write_rebase_session(repository, session)?;
            continue;
        }
        let oid = validated_oid(&step.commit_oid)?;
        let source_commit = repository
            .find_commit(oid)
            .map_err(|err| rebase_git_error(REBASE_EXECUTE_STEP, err))?;
        session.phase = SessionPhase::Applying;
        session.edit_commit_oid = oid.to_string();
        write_rebase_session(repository, session)?;
        repository
            .cherrypick(&source_commit, None)
            .map_err(|err| rebase_git_error(REBASE_CHERRY_PICK_STEP, err))?;
        let mut index =
            repository.index().map_err(|err| rebase_git_error(REBASE_CHERRY_PICK_STEP, err))?;
        if let Err(error) = structural_replay::record_stop_files(repository, environment, &index) {
            tracing::warn!(%error, "the files of the stopped step were not recorded");
        }
        if index.has_conflicts()
            && policy.is_enabled()
            && let Err(error) = structural_replay::resolve_merge_conflicts(repository, &mut index)
        {
            session.phase = SessionPhase::Conflict;
            write_rebase_session(repository, session)?;
            return Err(error.into());
        }
        if index.has_conflicts() {
            session.phase = SessionPhase::Conflict;
            session.edit_commit_oid = oid.to_string();
            write_rebase_session(repository, session)?;
            return Err(ReplayFailure::Conflict {
                commit_oid: oid.to_string(),
                paths: conflict_paths(&index)?,
            });
        }
        let head = match apply_index(source, repository, environment, &step, &source_commit) {
            Ok(head) => head,
            Err(error) => {
                // nothing was committed, so Continue picks again.
                unpick(repository)?;
                session.phase = SessionPhase::Replay;
                write_rebase_session(repository, session)?;
                return Err(error.into());
            }
        };
        checkpoint_commit(repository, session, head)?;
        if matches!(session.phase, SessionPhase::Edit) {
            return Ok(ReplayResult::Paused);
        }
    }
    let head = head_commit_at(repository, REBASE_EXECUTE_STEP)?;
    Ok(ReplayResult::Completed(RebaseExecution {
        sequencer_head_oid: head.id().to_string(),
        applied_step_count: session.applied_step_count,
        conflicted_commit_count: 0,
        pause: None,
    }))
}

fn increment_applied(count: u32) -> Result<u32, Error> {
    count.checked_add(1).ok_or_else(|| rebase_error(REBASE_EXECUTE_STEP, APPLIED_STEP_COUNT_DETAIL))
}

pub(super) fn apply_index(
    source: &Repository,
    repository: &Repository,
    environment: GitEnvironmentPolicy,
    step: &RebaseStep,
    commit: &Commit<'_>,
) -> Result<Oid, Error> {
    match step.action {
        RebaseAction::Pick | RebaseAction::Reword | RebaseAction::Edit => {
            let message = step_message(step, commit)?;
            commit_cherry_pick(source, repository, environment, commit, message)
        }
        RebaseAction::Squash | RebaseAction::Fixup => {
            amend_cherry_pick(source, repository, environment, commit, step.action)
        }
        RebaseAction::Drop => Err(rebase_error(REBASE_EXECUTE_STEP, SESSION_MISMATCH_DETAIL)),
    }
}

pub(super) fn checkpoint_commit(
    repository: &Repository,
    session: &mut RebaseSession,
    head: Oid,
) -> Result<(), Error> {
    session.phase = SessionPhase::Committing { head_oid: head.to_string() };
    write_rebase_session(repository, session)?;
    finish_commit(repository, session, head)
}

// Resolving writes files as the person sees them; a later pick compares them
// with what is stored.
fn restore_stored_form(repository: &Repository) -> Result<(), Error> {
    if !crate::checkout_filters::has_filter_settings(repository)? {
        return Ok(());
    }
    let mut checkout = git2::build::CheckoutBuilder::new();
    checkout.force();
    repository
        .checkout_head(Some(&mut checkout))
        .map_err(|err| rebase_git_error(REBASE_EXECUTE_STEP, err))
}

pub(super) fn require_nothing_to_lose(repository: &Repository, head: Oid) -> Result<(), Error> {
    require_no_unstaged_edits(repository)?;
    if !crate::checkout_filters::has_filter_settings(repository)? {
        return Ok(());
    }
    let failed = |err| rebase_git_error(REBASE_EXECUTE_STEP, err);
    let committed =
        repository.find_commit(head).and_then(|commit| commit.tree()).map_err(failed)?;
    let staged = repository.diff_tree_to_index(Some(&committed), None, None).map_err(failed)?;
    if staged.deltas().len() == 0 {
        return Ok(());
    }
    Err(rebase_error(REBASE_EXECUTE_STEP, STAGED_EDITS_DETAIL))
}

// The forced reset after a commit must not take edits with it. A file
// counts when neither as stored nor cleaned it matches the index.
pub(super) fn require_no_unstaged_edits(repository: &Repository) -> Result<(), Error> {
    if !crate::checkout_filters::has_filter_settings(repository)? {
        return Ok(());
    }
    let stored = modified_paths(repository)?;
    if stored.is_empty() {
        return Ok(());
    }
    let environment = GitEnvironmentPolicy::ScrubInherited;
    let cleaned = crate::external_filter::with_clean_filters(repository, environment, || {
        modified_paths(repository)
    })?;
    let edited: Vec<&str> = stored.intersection(&cleaned).map(String::as_str).collect();
    if edited.is_empty() {
        return Ok(());
    }
    let detail = format!("{UNSTAGED_EDITS_DETAIL}: {}", edited.join(", "));
    Err(rebase_error(REBASE_EXECUTE_STEP, detail))
}

fn modified_paths(repository: &Repository) -> Result<std::collections::BTreeSet<String>, Error> {
    let mut options = git2::DiffOptions::new();
    options.update_index(false);
    let diff = repository
        .diff_index_to_workdir(None, Some(&mut options))
        .map_err(|err| rebase_git_error(REBASE_EXECUTE_STEP, err))?;
    Ok(diff
        .deltas()
        .filter(|delta| delta.status() == git2::Delta::Modified)
        .filter_map(|delta| delta.new_file().path().map(|path| path.display().to_string()))
        .collect())
}

pub(super) fn finish_commit(
    repository: &Repository,
    session: &mut RebaseSession,
    head: Oid,
) -> Result<(), Error> {
    let step = session
        .plan
        .steps
        .get(session.next_step_index)
        .ok_or_else(|| rebase_error(REBASE_EXECUTE_STEP, SESSION_MISMATCH_DETAIL))?;
    if matches!(step.action, RebaseAction::Squash | RebaseAction::Fixup) {
        let previous = session
            .rewritten
            .last()
            .ok_or_else(|| rebase_error(REBASE_EXECUTE_STEP, SESSION_MISMATCH_DETAIL))?
            .1
            .clone();
        for (_, rewritten) in &mut session.rewritten {
            if *rewritten == previous {
                *rewritten = head.to_string();
            }
        }
    }
    session.rewritten.push((step.commit_oid.clone(), head.to_string()));
    repository.set_head_detached(head).map_err(|err| rebase_git_error(REBASE_EXECUTE_STEP, err))?;
    repository.cleanup_state().map_err(|err| rebase_git_error(REBASE_EXECUTE_STEP, err))?;
    restore_stored_form(repository)?;
    session.phase =
        if step.action == RebaseAction::Edit { SessionPhase::Edit } else { SessionPhase::Replay };
    session.edit_commit_oid = step.commit_oid.clone();
    session.next_step_index += NEXT_RANGE_POSITION;
    session.applied_step_count = increment_applied(session.applied_step_count)?;
    write_rebase_session(repository, session)
}

fn unpick(repository: &Repository) -> Result<(), Error> {
    let head = head_commit_at(repository, REBASE_EXECUTE_STEP)?;
    repository
        .reset(head.as_object(), git2::ResetType::Hard, None)
        .and_then(|()| repository.cleanup_state())
        .map_err(|err| rebase_git_error(REBASE_EXECUTE_STEP, err))
}

pub(super) fn amend_edit_commit(
    source: &Repository,
    repository: &Repository,
    environment: GitEnvironmentPolicy,
) -> Result<Oid, Error> {
    let tree =
        crate::commit::staged_tree(repository, |err| rebase_git_error(REBASE_AMEND_STEP, err))?;
    let head = head_commit_at(repository, REBASE_AMEND_STEP)?;
    let amended = rewrite_commit(
        source,
        repository,
        environment,
        (&head.author(), &head.committer()),
        head.message_raw_bytes(),
        tree.id(),
        head.parent_ids().collect(),
    )?;
    repository
        .set_head_detached(amended)
        .map_err(|err| rebase_git_error(REBASE_AMEND_STEP, err))?;
    Ok(amended)
}

pub(super) fn encode_rebase_session(session: &RebaseSession) -> Result<Vec<u8>, Error> {
    let state = serde_json::to_vec(session)
        .map_err(|err| rebase_error(REBASE_EXECUTE_STEP, err.to_string()))?;
    if state.len() as u64 > MAX_SESSION_BYTES {
        return Err(rebase_error(REBASE_EXECUTE_STEP, SESSION_SIZE_DETAIL));
    }
    Ok(state)
}

pub(super) fn write_rebase_session(
    repository: &Repository,
    session: &RebaseSession,
) -> Result<(), Error> {
    let state = encode_rebase_session(session)?;
    let mut temporary = tempfile::NamedTempFile::new_in(repository.path())
        .map_err(|err| rebase_error(REBASE_EXECUTE_STEP, err.to_string()))?;
    temporary
        .write_all(&state)
        .map_err(|err| rebase_error(REBASE_EXECUTE_STEP, err.to_string()))?;
    temporary
        .as_file()
        .sync_all()
        .map_err(|err| rebase_error(REBASE_EXECUTE_STEP, err.to_string()))?;
    temporary
        .persist(rebase_session_path(repository))
        .map_err(|err| rebase_error(REBASE_EXECUTE_STEP, err.to_string()))?;
    #[cfg(unix)]
    fs::File::open(repository.path())
        .and_then(|directory| directory.sync_all())
        .map_err(|err| rebase_error(REBASE_EXECUTE_STEP, err.to_string()))?;
    Ok(())
}

pub(super) fn read_rebase_session(repository: &Repository) -> Result<RebaseSession, Error> {
    let state = read_bounded_regular_file(&rebase_session_path(repository), MAX_SESSION_BYTES)?;
    let mut value: serde_json::Value = serde_json::from_slice(&state)
        .map_err(|err| rebase_error(REBASE_EXECUTE_STEP, err.to_string()))?;
    if value.get("version").and_then(serde_json::Value::as_u64)
        == Some(u64::from(LEGACY_SESSION_VERSION))
    {
        let object = value.as_object_mut().ok_or_else(invalid_recovery)?;
        if object.contains_key("aborted") {
            return Err(invalid_recovery());
        }
        object.insert("version".to_string(), serde_json::Value::from(SESSION_VERSION));
        object.insert("aborted".to_string(), serde_json::Value::Bool(false));
    }
    let mut session: RebaseSession = serde_json::from_value(value)
        .map_err(|err| rebase_error(REBASE_EXECUTE_STEP, err.to_string()))?;
    if session.rewritten.is_empty() && session.next_step_index > 0 && !session.publication_only {
        session.rewritten = recover_rewritten_mappings(repository, &session)?;
    }
    Ok(session)
}

fn recover_rewritten_mappings(
    repository: &Repository,
    session: &RebaseSession,
) -> Result<Vec<(String, String)>, Error> {
    let mut chain = Vec::new();
    let mut cursor = head_commit_at(repository, REBASE_EXECUTE_STEP)?;
    let upstream = validated_oid(&session.plan.upstream_oid)?;
    while cursor.id() != upstream {
        chain.push(cursor.id().to_string());
        if chain.len() > session.next_step_index {
            return Err(rebase_error(REBASE_EXECUTE_STEP, SESSION_MISMATCH_DETAIL));
        }
        cursor = cursor.parent(0).map_err(|error| rebase_git_error(REBASE_EXECUTE_STEP, error))?;
    }
    chain.reverse();
    let mut group: usize = 0;
    let mut mappings = Vec::new();
    for step in session.plan.steps.iter().take(session.next_step_index) {
        match step.action {
            RebaseAction::Drop => {}
            RebaseAction::Squash | RebaseAction::Fixup => {
                let oid = chain
                    .get(group.checked_sub(NEXT_RANGE_POSITION).ok_or_else(|| {
                        rebase_error(REBASE_EXECUTE_STEP, SESSION_MISMATCH_DETAIL)
                    })?)
                    .ok_or_else(|| rebase_error(REBASE_EXECUTE_STEP, SESSION_MISMATCH_DETAIL))?;
                mappings.push((step.commit_oid.clone(), oid.clone()));
            }
            RebaseAction::Pick | RebaseAction::Reword | RebaseAction::Edit => {
                let oid = chain
                    .get(group)
                    .ok_or_else(|| rebase_error(REBASE_EXECUTE_STEP, SESSION_MISMATCH_DETAIL))?;
                mappings.push((step.commit_oid.clone(), oid.clone()));
                group += NEXT_RANGE_POSITION;
            }
        }
    }
    if group != chain.len() {
        return Err(rebase_error(REBASE_EXECUTE_STEP, SESSION_MISMATCH_DETAIL));
    }
    Ok(mappings)
}

pub(super) fn validate_rebase_session(
    source_repository: &Repository,
    sequencer_repository: &Repository,
    pause: &RebasePause,
    session: &RebaseSession,
) -> Result<(), Error> {
    if session.version != SESSION_VERSION {
        return Err(rebase_error(REBASE_EXECUTE_STEP, SESSION_VERSION_DETAIL));
    }
    if session.publication_only {
        let target = validate_publication_plan(source_repository, &session.plan)?;
        if !matches!(&session.phase, SessionPhase::Complete { head_oid }
            if *head_oid == target.to_string())
            && !matches!(session.phase, SessionPhase::Replay)
        {
            return Err(rebase_error(REBASE_EXECUTE_STEP, SESSION_MISMATCH_DETAIL));
        }
    } else {
        validate_rebase_plan(source_repository, &session.plan)?;
    }
    if canonical_repository_path(source_repository)? != session.source_git_dir {
        return Err(rebase_error(REBASE_EXECUTE_STEP, SESSION_REPOSITORY_DETAIL));
    }
    let applied = session
        .plan
        .steps
        .iter()
        .take(session.next_step_index)
        .filter(|step| step.action != RebaseAction::Drop)
        .count();
    if session.next_step_index > session.plan.steps.len()
        || rebase_step_index(applied)? != session.applied_step_count
    {
        return Err(rebase_error(REBASE_EXECUTE_STEP, SESSION_MISMATCH_DETAIL));
    }
    match &session.phase {
        SessionPhase::Conflict | SessionPhase::Applying | SessionPhase::Committing { .. } => {
            let step = session
                .plan
                .steps
                .get(session.next_step_index)
                .ok_or_else(|| rebase_error(REBASE_EXECUTE_STEP, SESSION_MISMATCH_DETAIL))?;
            if step.commit_oid != session.edit_commit_oid || step.action == RebaseAction::Drop {
                return Err(rebase_error(REBASE_EXECUTE_STEP, SESSION_MISMATCH_DETAIL));
            }
        }
        SessionPhase::Complete { head_oid } => {
            if session.next_step_index != session.plan.steps.len()
                || sequencer_repository
                    .refname_to_id(DETACHED_HEAD_REF)
                    .map_err(|err| rebase_git_error(REBASE_EXECUTE_STEP, err))?
                    != validated_oid(head_oid)?
            {
                return Err(rebase_error(REBASE_EXECUTE_STEP, SESSION_MISMATCH_DETAIL));
            }
        }
        SessionPhase::Edit => {
            let previous = session
                .next_step_index
                .checked_sub(NEXT_RANGE_POSITION)
                .and_then(|position| session.plan.steps.get(position))
                .ok_or_else(|| rebase_error(REBASE_EXECUTE_STEP, SESSION_MISMATCH_DETAIL))?;
            if previous.action != RebaseAction::Edit
                || previous.commit_oid != session.edit_commit_oid
            {
                return Err(rebase_error(REBASE_EXECUTE_STEP, SESSION_MISMATCH_DETAIL));
            }
        }
        SessionPhase::Replay => {}
    }
    let next_step_index = usize::try_from(pause.next_step_index)
        .map_err(|err| rebase_error(REBASE_EXECUTE_STEP, err.to_string()))?;
    validated_oid(&pause.edit_commit_oid)?;
    if !session.publication_only && matches!(session.phase, SessionPhase::Complete { .. }) {
        let position = session
            .plan
            .steps
            .iter()
            .position(|step| step.commit_oid == pause.edit_commit_oid)
            .ok_or_else(|| rebase_error(REBASE_EXECUTE_STEP, SESSION_MISMATCH_DETAIL))?;
        if next_step_index <= session.next_step_index
            && (next_step_index == position || next_step_index == position + NEXT_RANGE_POSITION)
        {
            return Ok(());
        }
    }
    if next_step_index != session.next_step_index
        || pause.edit_commit_oid != session.edit_commit_oid
    {
        return Err(rebase_error(REBASE_EXECUTE_STEP, SESSION_MISMATCH_DETAIL));
    }
    Ok(())
}

fn rebase_session_path(repository: &Repository) -> PathBuf {
    repository.path().join(REBASE_SESSION_FILE)
}

pub(super) fn validate_sequencer_path(source: &Repository, value: &str) -> Result<PathBuf, Error> {
    let root = sequencer_root(source)?;
    let path = Path::new(value);
    if path.parent() != Some(root.as_path()) {
        return Err(rebase_error(
            REBASE_EXECUTE_STEP,
            format!("{EARLIER_LOCATION_DETAIL}: {value}"),
        ));
    }
    validate_recovery_directory(&root)?;
    validate_sequencer_in_root(path, &root).map_err(|error| preserved_sequencer_error(error, value))
}

fn commit_cherry_pick(
    source: &Repository,
    repository: &Repository,
    environment: GitEnvironmentPolicy,
    source_commit: &Commit<'_>,
    message: &str,
) -> Result<Oid, Error> {
    let tree = crate::commit::staged_tree(repository, |err| {
        rebase_git_error(REBASE_CHERRY_PICK_STEP, err)
    })?;
    let parent = head_commit_at(repository, REBASE_CHERRY_PICK_STEP)?;
    let committer = source
        .committer_from_env()
        .map_err(|err| rebase_git_error(REBASE_CHERRY_PICK_STEP, err))?;
    rewrite_commit(
        source,
        repository,
        environment,
        (&source_commit.author(), &committer),
        message.as_bytes(),
        tree.id(),
        vec![parent.id()],
    )
}

fn amend_cherry_pick(
    source: &Repository,
    repository: &Repository,
    environment: GitEnvironmentPolicy,
    source_commit: &Commit<'_>,
    action: RebaseAction,
) -> Result<Oid, Error> {
    let tree =
        crate::commit::staged_tree(repository, |err| rebase_git_error(REBASE_AMEND_STEP, err))?;
    let head = head_commit_at(repository, REBASE_AMEND_STEP)?;
    let message = match action {
        RebaseAction::Squash => {
            let previous = commit_message(&head, REBASE_AMEND_STEP)?;
            let source = folded_message(commit_message(source_commit, REBASE_AMEND_STEP)?);
            if source.is_empty() {
                previous.to_string()
            } else {
                format!("{previous}{SQUASH_MESSAGE_SEPARATOR}{source}")
            }
        }
        RebaseAction::Fixup => commit_message(&head, REBASE_AMEND_STEP)?.to_string(),
        RebaseAction::Pick | RebaseAction::Reword | RebaseAction::Edit | RebaseAction::Drop => {
            return Err(rebase_error(REBASE_AMEND_STEP, SQUASH_POSITION_DETAIL));
        }
    };
    rewrite_commit(
        source,
        repository,
        environment,
        (&head.author(), &head.committer()),
        message.as_bytes(),
        tree.id(),
        head.parent_ids().collect(),
    )
}

fn folded_message(message: &str) -> &str {
    if !message.starts_with(SQUASH_SUBJECT_PREFIX) {
        return message;
    }
    match message.split_once('\n') {
        Some((_, body)) => body.trim_start_matches('\n'),
        None => "",
    }
}

fn validate_step_message(step: &RebaseStep, source_subject: Option<&str>) -> Result<(), Error> {
    if let Some(message) = step.message.as_deref()
        && message.contains('\0')
    {
        return Err(Error::Validation {
            reason: "rebase message must not contain NUL".to_string(),
        });
    }
    match step.action {
        RebaseAction::Reword => {
            let message = step
                .message
                .as_deref()
                .ok_or_else(|| rebase_error(REBASE_PARSE_STEP, REWORD_MESSAGE_DETAIL))?;
            if message.is_empty() {
                return Err(rebase_error(REBASE_PARSE_STEP, REWORD_MESSAGE_DETAIL));
            }
        }
        RebaseAction::Pick
        | RebaseAction::Edit
        | RebaseAction::Squash
        | RebaseAction::Fixup
        | RebaseAction::Drop => {
            if step.message.is_some() && step.message.as_deref() != source_subject {
                return Err(rebase_error(REBASE_PARSE_STEP, UNEXPECTED_MESSAGE_DETAIL));
            }
        }
    }
    Ok(())
}

fn requires_source_message(action: RebaseAction) -> bool {
    matches!(action, RebaseAction::Pick | RebaseAction::Edit | RebaseAction::Squash)
}

fn step_message<'a>(step: &'a RebaseStep, source_commit: &'a Commit<'_>) -> Result<&'a str, Error> {
    match step.action {
        RebaseAction::Reword => step
            .message
            .as_deref()
            .ok_or_else(|| rebase_error(REBASE_EXECUTE_STEP, REWORD_MESSAGE_DETAIL)),
        RebaseAction::Pick | RebaseAction::Edit => {
            commit_message(source_commit, REBASE_EXECUTE_STEP)
        }
        RebaseAction::Squash | RebaseAction::Fixup | RebaseAction::Drop => {
            Err(rebase_error(REBASE_EXECUTE_STEP, SQUASH_POSITION_DETAIL))
        }
    }
}

fn commit_message<'a>(commit: &'a Commit<'_>, operation: &'static str) -> Result<&'a str, Error> {
    commit.message().map_err(|_| rebase_error(operation, COMMIT_MESSAGE_DETAIL))
}

pub(super) fn head_commit_at<'repo>(
    repository: &'repo Repository,
    operation: &'static str,
) -> Result<Commit<'repo>, Error> {
    repository
        .head()
        .and_then(|head| head.peel_to_commit())
        .map_err(|err| rebase_git_error(operation, err))
}
