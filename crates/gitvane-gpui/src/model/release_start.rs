use shared_errors::{Error, FlowRejection, ReleaseRejection, Result};
use shared_types::TAG_REF_PREFIX;
use shared_types::agent_runtime::IsolationClass;
use shared_types::branch_integration::BranchIntegrationRequest;
use shared_types::flow::{FlowDefinition, FlowExecution, FlowExecutionState};
use shared_types::release_flow::{
    PromotionChange, ReleaseAction, ReleaseEffect, ReleaseObject, ReleasePreview, ReleaseTagState,
};
use workspace_runtime::release_service::{command_digest, put_backs, settled_results};

use crate::copy;

const SHORT_OID_CHARACTERS: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReleaseSubject {
    New { flow_id: String, version: u32 },
    Continue { id: String, revision: u64 },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReleaseStartAction {
    Preview,
    Approve,
    Close,
    AskStop,
    KeepOpen,
    Stop { put_back: bool },
    Continue(String),
    OpenConflict(String),
    OpenPullRequest(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseStepRow {
    pub title: String,
    pub details: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseAsk {
    pub subject: ReleaseSubject,
    pub path: String,
    pub tag_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseStop {
    pub done: Vec<String>,
    pub put_back: Vec<String>,
    pub pushed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseStopRequest {
    pub id: String,
    pub revision: u64,
    pub path: String,
    pub put_back: bool,
}

#[derive(Debug, Default)]
pub struct ReleaseStartModel {
    subject: Option<ReleaseSubject>,
    path: Option<String>,
    stop: Option<ReleaseStop>,
    stop_sent: bool,
    tag: String,
    preview: Option<(ReleasePreview, String)>,
    steps: Vec<ReleaseStepRow>,
    loading: bool,
}

impl ReleaseStartModel {
    pub fn subject(&self) -> Option<&ReleaseSubject> {
        self.subject.as_ref()
    }

    pub fn open(&mut self, subject: ReleaseSubject, path: Option<String>) {
        *self = Self { subject: Some(subject), path, ..Self::default() };
    }

    pub fn close(&mut self) {
        *self = Self::default();
    }

    pub fn is_open(&self) -> bool {
        self.subject.is_some()
    }

    pub fn is_loading(&self) -> bool {
        self.loading
    }

    pub fn tag(&self) -> &str {
        &self.tag
    }

    pub fn path(&self) -> Option<&str> {
        self.path.as_deref()
    }

    pub fn names_tag(&self) -> bool {
        matches!(self.subject, Some(ReleaseSubject::New { .. }))
    }

    pub fn set_tag(&mut self, tag: String) {
        self.tag = tag;
        self.preview = None;
        self.steps.clear();
    }

    pub fn set_path(&mut self, path: String) {
        if self.names_tag() && self.path.as_ref() != Some(&path) {
            self.path = Some(path);
            self.set_tag(self.tag.clone());
        }
    }

    pub fn tag_name(&self) -> Option<String> {
        let tag = self.tag.trim();
        (!tag.is_empty()).then(|| tag.to_owned())
    }

    fn ask(&self) -> Option<ReleaseAsk> {
        Some(ReleaseAsk {
            subject: self.subject.clone()?,
            path: self.path.clone()?,
            tag_name: self.tag_name(),
        })
    }

    pub fn begin_load(&mut self) -> Option<ReleaseAsk> {
        if self.loading {
            return None;
        }
        let ask = self.ask()?;
        self.loading = true;
        Some(ask)
    }

    pub fn asks(&self, asked: &ReleaseAsk) -> bool {
        self.ask().as_ref() == Some(asked)
    }

    pub fn can_stop(&self) -> bool {
        matches!(self.subject, Some(ReleaseSubject::Continue { .. }))
    }

    pub fn stopping(&self) -> Option<&ReleaseStop> {
        self.stop.as_ref()
    }

    pub fn ask_stop(&mut self, execution: &FlowExecution) -> Result<()> {
        self.stop = Some(release_stop(execution)?);
        Ok(())
    }

    pub fn keep_open(&mut self) {
        self.stop = None;
    }

    pub fn begin_stop(&mut self, put_back: bool) -> Option<ReleaseStopRequest> {
        if self.loading {
            return None;
        }
        let restore = put_back && !self.stop.as_ref()?.put_back.is_empty();
        let Some(ReleaseSubject::Continue { id, revision }) = &self.subject else {
            return None;
        };
        let request = ReleaseStopRequest {
            id: id.clone(),
            revision: *revision,
            path: self.path.clone()?,
            put_back: restore,
        };
        self.loading = true;
        self.stop_sent = true;
        Some(request)
    }

    pub fn stop_sent(&self) -> bool {
        self.stop_sent
    }

    pub fn begin_approval(&mut self) -> Option<(ReleaseAsk, String, Vec<String>)> {
        if !self.can_approve() {
            return None;
        }
        let ask = self.ask()?;
        let (preview, digest) = self.preview.as_ref()?;
        let commands = preview
            .plan
            .steps
            .iter()
            .filter_map(|step| match &step.action {
                ReleaseAction::Command { command, .. } => Some(command_digest(command)),
                _ => None,
            })
            .collect();
        let digest = digest.clone();
        self.loading = true;
        Some((ask, digest, commands))
    }

    pub fn finish_load(&mut self) {
        self.loading = false;
    }

    pub fn receive(
        &mut self,
        preview: ReleasePreview,
        digest: String,
        definition: Option<&FlowDefinition>,
    ) {
        if self.tag.is_empty()
            && let Some(tag) = &preview.suggested_tag
        {
            self.tag.clone_from(tag);
        }
        self.steps = step_rows(&preview, definition);
        self.preview = Some((preview, digest));
    }

    pub fn steps(&self) -> &[ReleaseStepRow] {
        &self.steps
    }

    pub fn blocks(&self) -> Vec<String> {
        self.preview
            .iter()
            .flat_map(|(preview, _)| &preview.blocks)
            .map(|block| texts::outcomes::release_rejection(&block.reason))
            .collect()
    }

    pub fn notices(&self) -> Vec<String> {
        let mut lines: Vec<String> = self
            .preview
            .iter()
            .flat_map(|(preview, _)| &preview.notices)
            .map(|notice| texts::outcomes::release_rejection(&notice.reason))
            .collect();
        if !lines.is_empty() {
            let hint = if self.tags_server_commit() {
                copy::RELEASE_REPLACED_HINT
            } else {
                copy::RELEASE_REPLACED_KEPT_HINT
            };
            lines.push(hint.to_owned());
        }
        lines
    }

    fn tags_server_commit(&self) -> bool {
        self.preview.iter().any(|(preview, _)| {
            let on_server = |after: &ReleaseObject| {
                preview.notices.iter().any(|notice| {
                    matches!(&notice.reason, ReleaseRejection::TargetReplaced { found, .. }
                        if matches!(after, ReleaseObject::Known(oid) if oid == found))
                })
            };
            preview.plan.steps.iter().any(|step| {
                matches!(&step.action, ReleaseAction::Push { refs, .. }
                if refs.iter().any(|pushed| pushed.ref_name.starts_with(TAG_REF_PREFIX)
                    && (pushed.replaces.is_some() || on_server(&pushed.after))))
            })
        })
    }

    pub fn can_approve(&self) -> bool {
        !self.loading && self.preview.as_ref().is_some_and(|(preview, _)| preview.blocks.is_empty())
    }
}

pub fn release_done_lines(execution: &FlowExecution) -> Vec<String> {
    let results = execution.release.iter().flat_map(|release| &release.results);
    results.filter_map(|result| done_line(&result.effect)).collect()
}

fn release_stop(execution: &FlowExecution) -> Result<ReleaseStop> {
    let run = execution
        .release
        .as_deref()
        .ok_or(Error::Flow { reason: FlowRejection::ExecutionUnavailable })?;
    let results = settled_results(run);
    let done = results.iter().filter_map(|result| done_line(&result.effect)).collect();
    let put_back =
        put_backs(execution)?.iter().filter_map(|result| put_back_line(&result.effect)).collect();
    let pushed = results.iter().any(|result| {
        matches!(result.effect, ReleaseEffect::Pushed { .. } | ReleaseEffect::PushUnknown { .. })
    });
    Ok(ReleaseStop { done, put_back, pushed })
}

fn done_line(effect: &ReleaseEffect) -> Option<String> {
    match effect {
        ReleaseEffect::Promoted { target_ref, after, .. } => {
            Some(copy::release_promoted(target_ref, short(after)))
        }
        ReleaseEffect::Tagged { name, target, created: true, .. } => {
            Some(copy::release_tag(name, short(target)))
        }
        ReleaseEffect::Pushed { remote, ref_name, found_done: false, .. } => {
            Some(copy::release_was_pushed(ref_name, remote))
        }
        ReleaseEffect::Pushed { remote, ref_name, found_done: true, .. } => {
            Some(copy::release_was_there(ref_name, remote))
        }
        ReleaseEffect::ConflictOpened { session, .. } => Some(copy::release_merge_opened(
            &session.source_ref,
            &session.target_ref,
            short(&session.expected_target_oid),
        )),
        ReleaseEffect::PushUnknown { remote, ref_name, .. } => {
            Some(copy::release_maybe_pushed(ref_name, remote))
        }
        ReleaseEffect::PutBack { target_ref, to, .. } => {
            Some(copy::release_was_put_back(target_ref, to.as_deref().map(short)))
        }
        ReleaseEffect::TagRemoved { name, .. } => Some(copy::release_was_tag_removed(name)),
        _ => None,
    }
}

fn put_back_line(effect: &ReleaseEffect) -> Option<String> {
    match effect {
        ReleaseEffect::Promoted { target_ref, before, .. } => {
            Some(copy::release_put_back(target_ref, before.as_deref().map(short)))
        }
        ReleaseEffect::Tagged { name, .. } => Some(copy::release_tag_removed(name)),
        _ => None,
    }
}

fn step_rows(preview: &ReleasePreview, definition: Option<&FlowDefinition>) -> Vec<ReleaseStepRow> {
    preview
        .plan
        .steps
        .iter()
        .map(|step| {
            let title = definition
                .and_then(|definition| definition.nodes.iter().find(|node| node.id == step.node_id))
                .map_or_else(
                    || step.node_id.clone(),
                    |node| copy::step_name(&node.id, &node.label),
                );
            let mut details = action_lines(&step.action);
            for list in preview.commits.iter().filter(|list| list.node_id == step.node_id) {
                details.push(copy::release_commits(&list.ref_name, list.total));
                details.extend(
                    list.commits
                        .iter()
                        .map(|commit| format!("{} {}", short(&commit.oid), commit.summary)),
                );
            }
            ReleaseStepRow { title, details }
        })
        .collect()
}

fn action_lines(action: &ReleaseAction) -> Vec<String> {
    match action {
        ReleaseAction::Fetch { address } => {
            vec![copy::release_fetch(&address.remote, &address.shown_url)]
        }
        ReleaseAction::Promote { source_ref, target_ref, change, source_move, .. } => {
            let mut lines = vec![copy::release_promote(source_ref, target_ref)];
            if let Some(moved) = source_move {
                let from = moved.before.as_deref().map(short);
                lines.push(copy::release_source_move(source_ref, from));
            }
            match change {
                PromotionChange::Nothing {} => lines.push(copy::RELEASE_NOTHING.to_owned()),
                PromotionChange::FastForward { commits } => {
                    lines.push(copy::labelled(copy::FLOW_RELEASE_FAST_FORWARD_ONLY, commits));
                }
                PromotionChange::Merge { commits, .. } => {
                    lines.push(copy::labelled(copy::FLOW_RELEASE_MERGE_COMMIT, commits));
                }
                PromotionChange::Conflict { paths, omitted, .. } => {
                    lines.push(copy::RELEASE_CONFLICT.to_owned());
                    lines.extend(paths.iter().cloned());
                    if *omitted > 0 {
                        lines.push(copy::labelled(copy::RELEASE_MORE_PATHS, omitted));
                    }
                }
            }
            lines
        }
        ReleaseAction::Tag { name, target, message, state } => {
            let mut lines = vec![copy::release_tag(name, object(target))];
            lines.extend(message.iter().flat_map(|text| text.lines()).map(copy::release_quoted));
            match state {
                ReleaseTagState::Create {} => {}
                ReleaseTagState::KeepLocal { object } => {
                    lines.push(copy::labelled(copy::RELEASE_TAG_EXISTS, short(object)));
                }
            }
            lines
        }
        ReleaseAction::Push { address, refs, hook } => {
            let mut lines = vec![copy::release_push(&address.remote, &address.shown_url)];
            for pushed in refs {
                let before = pushed.before.as_deref().map(short);
                let after = object(&pushed.after);
                lines.push(match &pushed.found {
                    Some(found) => copy::release_on_server(&pushed.ref_name, short(found)),
                    None => {
                        copy::release_pushed_ref(&pushed.ref_name, before, &after, pushed.commits)
                    }
                });
                if let Some(old) = &pushed.replaces {
                    lines.push(copy::release_replaces_tag(short(old)));
                }
            }
            if hook.is_some() {
                lines.push(copy::RELEASE_HOOK.to_owned());
            }
            lines
        }
        ReleaseAction::Command { command, commit, isolation, timeout_secs } => {
            let place = match isolation {
                IsolationClass::MicroVm => copy::RELEASE_IN_MICRO_VM,
                IsolationClass::Host => copy::RELEASE_ON_THIS_COMPUTER,
            };
            let mut lines =
                vec![copy::release_command(object(commit), *timeout_secs), place.to_owned()];
            lines.extend(command.lines().map(copy::release_quoted));
            lines.push(copy::labelled(copy::RELEASE_DIGEST, command_digest(command)));
            lines
        }
        ReleaseAction::Undecided {} => vec![copy::RELEASE_UNDECIDED.to_owned()],
    }
}

fn object(value: &ReleaseObject) -> String {
    match value {
        ReleaseObject::Known(oid) => short(oid),
        ReleaseObject::ProducedBy(node) => copy::labelled(copy::RELEASE_RESULT_OF, node),
    }
}

fn short(oid: &str) -> String {
    oid.chars().take(SHORT_OID_CHARACTERS).collect()
}

pub fn release_conflict(execution: &FlowExecution) -> Option<BranchIntegrationRequest> {
    if execution.state != FlowExecutionState::Unavailable {
        return None;
    }
    match &execution.release.as_deref()?.results.last()?.effect {
        ReleaseEffect::ConflictOpened { session, .. } => Some(session.as_ref().clone()),
        _ => None,
    }
}
