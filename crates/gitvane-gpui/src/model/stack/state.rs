use super::*;
use crate::symbols;
use std::borrow::Cow;

impl StackModel {
    pub fn close(&mut self) {
        self.expanded.clear();
        self.expanded_restores.clear();
        self.all_restores = false;
        self.all_candidates = false;
        self.menu_open = false;
        self.preview = None;
        self.pending = None;
        self.imports_detected = false;
        self.import_review = None;
        self.pause_choice = None;
        self.gate.begin();
    }

    pub fn begin_load(&mut self) -> u64 {
        self.gate.begin()
    }

    pub fn mark_restores_unloaded(&mut self) {
        self.restores_loaded = false;
    }

    pub fn generation(&self) -> u64 {
        self.gate.current()
    }

    pub fn admits(&self, generation: u64) -> bool {
        self.gate.admits(generation)
    }

    pub fn set_data(&mut self, data: StackPanelData, now: i64) {
        self.refreshed_at = Some(now);
        let selected_id = data.selected.as_ref().map(|stack| stack.id.as_str().to_owned());
        let selected = selected_id.as_deref();
        let other_stack = |id: &StackId| selected != Some(id.as_str());
        if self.preview.as_ref().is_some_and(|preview| other_stack(&preview.stack_id))
            || self.submission.as_ref().is_some_and(|preview| other_stack(&preview.stack_id))
            || self
                .land_offer
                .as_ref()
                .is_some_and(|(offer, _)| other_stack(&offer.preview.stack_id))
        {
            self.clear_restack_preview();
        }
        let layers = |stack: Option<&Stack>| {
            stack.map(|stack| {
                stack
                    .nodes
                    .iter()
                    .map(|node| (node.branch_name.clone(), node.tip_oid.clone()))
                    .collect::<Vec<_>>()
            })
        };
        let shown = self.data.as_ref().and_then(|data| data.selected.as_ref());
        if shown.is_some() && layers(shown) != layers(data.selected.as_ref()) {
            self.landed = None;
            self.drop_recalled_receipts();
        }
        self.trim_disclosures(&data);
        if data.operations.is_empty() && data.recoverable_operations.is_empty() {
            self.show_recoveries = false;
        }
        self.data = Some(data);
        self.restores_loaded = true;
        let stale = matches!(
            &self.renaming,
            Some(id) if selected_id.as_deref() != Some(id.as_str())
        );
        if stale {
            self.close_form();
        }
    }

    fn trim_disclosures(&mut self, data: &StackPanelData) {
        let branches: BTreeSet<&str> = data
            .selected
            .iter()
            .flat_map(|stack| stack.nodes.iter().map(|node| node.branch_name.as_str()))
            .collect();
        self.collapsed.retain(|branch| branches.contains(branch.as_str()));
        self.focus = self.focus.take().filter(|focus| branches.contains(focus.as_str()));
        let operations: BTreeSet<&str> =
            all_operations(data).map(|operation| operation.id.as_str()).collect();
        self.expanded_operations.retain(|id| operations.contains(id.as_str()));
        let restores: BTreeSet<&str> =
            data.restore_points.iter().map(|point| point.operation_id.as_str()).collect();
        self.expanded_restores.retain(|id| restores.contains(id.as_str()));
    }

    pub fn unannounced_empty_trunk(&mut self, is_local: impl Fn(&str) -> bool) -> bool {
        let Some(selected) = self.data.as_ref().and_then(|data| data.selected.as_ref()) else {
            return false;
        };
        let key = copy::stack_trunk_key(selected.id.as_str(), &selected.trunk_branch);
        let missing = selected.nodes.is_empty() && !is_local(selected.trunk_branch.as_str());
        let unannounced = !self.warned_trunks.contains(&key);
        if missing && unannounced {
            self.warned_trunks.push(key);
        }
        missing && unannounced
    }

    pub fn unannounced_unsupported(&mut self, details: Vec<String>) -> Vec<String> {
        let unannounced: Vec<String> = details
            .into_iter()
            .filter(|detail| !self.warned_unsupported.contains(detail))
            .collect();
        self.warned_unsupported.extend(unannounced.iter().cloned());
        unannounced
    }

    pub fn select_pause(&mut self, index: usize) -> Result<(), StackRefusal> {
        let data = self.data.as_ref().ok_or(StackRefusal::NoSelection)?;
        let operation = self.latest_paused(data).ok_or(StackRefusal::NoPause)?;
        let pause = paused_pauses(operation).get(index).ok_or(StackRefusal::UnknownRow)?;
        self.pause_choice = Some((operation.id.as_str().to_owned(), pause.branch_name.clone()));
        Ok(())
    }

    pub fn resolver_path(&self) -> Result<PathBuf, StackRefusal> {
        let data = self.data.as_ref().ok_or(StackRefusal::NoSelection)?;
        let operation = self.latest_paused(data).ok_or(StackRefusal::NoPause)?;
        let pause =
            selected_pause(operation, self.pause_choice.as_ref()).ok_or(StackRefusal::NoPause)?;
        pause_worktree(pause)
    }

    pub fn conflict_agent_target(&self) -> Result<(String, String), StackRefusal> {
        let data = self.data.as_ref().ok_or(StackRefusal::NoSelection)?;
        let operation = self.latest_paused(data).ok_or(StackRefusal::NoPause)?;
        let pause =
            selected_pause(operation, self.pause_choice.as_ref()).ok_or(StackRefusal::NoPause)?;
        Ok((operation.id.as_str().to_owned(), pause.branch_name.clone()))
    }

    pub fn conflict_agent_plan(&self) -> Result<StackPlan, StackRefusal> {
        let (operation_id, branch_name) = self.conflict_agent_target()?;
        Ok(StackPlan::ConflictAgent { operation_id, branch_name })
    }

    fn proposed_run(&self) -> Result<(String, String, AgentRunId), StackRefusal> {
        let (operation_id, branch_name) = self.conflict_agent_target()?;
        self.agent_track
            .as_ref()
            .filter(|track| {
                track.proposal.is_some()
                    && track.operation_id == operation_id
                    && track.branch_name == branch_name
            })
            .map(|track| (operation_id, branch_name, track.run_id))
            .ok_or(StackRefusal::NoAgentProposal)
    }

    pub fn accept_agent_plan(&self) -> Result<StackPlan, StackRefusal> {
        let (operation_id, branch_name, run_id) = self.proposed_run()?;
        Ok(StackPlan::AcceptConflictAgent { operation_id, branch_name, run_id })
    }

    pub fn reject_agent_plan(&self) -> Result<StackPlan, StackRefusal> {
        let (operation_id, branch_name, run_id) = self.proposed_run()?;
        Ok(StackPlan::RejectConflictAgent { operation_id, branch_name, run_id })
    }

    pub fn set_conflict_agent(
        &mut self,
        lane: Option<ConflictAgentLane>,
        draft: Option<ConflictAgentDraft>,
    ) -> Option<AgentRunId> {
        self.agent_lane = match lane {
            Some(_) => AgentLane::Offered,
            None => AgentLane::Withheld,
        };
        let (operation_id, branch_name) = self.conflict_agent_target().ok()?;
        let draft = draft?;
        if self.agent_track.as_ref().is_some_and(|track| track.run_id == draft.run_id) {
            return None;
        }
        let pending = draft.proposal.is_none();
        self.agent_track = Some(AgentTrack {
            operation_id,
            branch_name,
            run_id: draft.run_id,
            proposal: draft.proposal,
        });
        pending.then_some(draft.run_id)
    }

    pub fn track_agent_run(&mut self, run_id: AgentRunId) -> Result<(), StackRefusal> {
        let (operation_id, branch_name) = self.conflict_agent_target()?;
        self.agent_track = Some(AgentTrack { operation_id, branch_name, run_id, proposal: None });
        Ok(())
    }

    pub fn set_agent_proposal(&mut self, run_id: AgentRunId, proposal: ConflictAgentProposal) {
        if let Some(track) = self.agent_track.as_mut().filter(|track| track.run_id == run_id) {
            track.proposal = Some(proposal);
        }
    }

    pub fn forget_agent_run(&mut self) {
        self.agent_track = None;
    }

    pub fn pending_agent_probe(&self) -> Option<(String, String)> {
        self.conflict_agent_target().ok()
    }

    pub fn resolve_branch(&mut self, index: usize) -> Result<PathBuf, StackRefusal> {
        let branch = self.node(index)?.branch_name.clone();
        let data = self.data.as_ref().ok_or(StackRefusal::NoSelection)?;
        let operation = self.latest_paused(data).ok_or(StackRefusal::NoPause)?;
        let pause = paused_pauses(operation)
            .iter()
            .find(|pause| pause.branch_name == branch)
            .ok_or(StackRefusal::NoPause)?;
        let path = pause_worktree(pause)?;
        let operation_id = operation.id.as_str().to_owned();
        self.pause_choice = Some((operation_id, branch));
        Ok(path)
    }

    pub fn take_failures(&mut self) -> Vec<String> {
        let Some(data) = &self.data else {
            return Vec::new();
        };
        if matches!(
            data.listing.discovery_state,
            shared_types::StackDiscoveryState::RepositoryUnavailable
        ) {
            return Vec::new();
        }
        let failed: Vec<(&str, &String)> = all_operations(data)
            .filter_map(|operation| match &operation.state {
                StackOperationState::Failed { detail } => Some((operation.id.as_str(), detail)),
                _ => None,
            })
            .collect();
        self.reported_failures.retain(|reported| failed.iter().any(|(id, _)| id == reported));
        let mut lines = Vec::new();
        for (id, detail) in failed {
            if !self.reported_failures.iter().any(|reported| reported == id) {
                self.reported_failures.push(id.to_owned());
                lines.push(detail.clone());
            }
        }
        lines
    }

    fn latest_paused<'a>(&self, data: &'a StackPanelData) -> Option<&'a StackOperation> {
        let stack = data.selected.as_ref()?;
        data.operations.iter().rev().find(|operation| {
            operation.stack_id == stack.id && !paused_pauses(operation).is_empty()
        })
    }

    fn reparent_offered(&self, branch: &str) -> bool {
        self.upstream
            .as_ref()
            .and_then(|check| check.banner.as_ref())
            .is_some_and(|banner| banner.plan.edge.child_branch == branch)
    }

    pub fn set_imports(&mut self, imports: Vec<StackImportOffer>) {
        self.imports = imports;
        self.imports_detected = true;
        self.import_review = None;
    }

    fn visible_imports(&self) -> impl Iterator<Item = (usize, &StackImportOffer)> {
        self.imports.iter().enumerate().filter(|(_, offer)| !self.already_imported(offer))
    }

    fn already_imported(&self, offer: &StackImportOffer) -> bool {
        let snapshot = &offer.preview.snapshot;
        self.data.iter().flat_map(|data| data.listing.stacks.iter()).any(|stack| {
            matches!(
                &stack.provenance,
                StackProvenance::Imported { record }
                    if record.snapshot.tool == snapshot.tool
                        && record.snapshot.location == snapshot.location
                        && record.snapshot.digest == snapshot.digest
            )
        })
    }

    pub fn attention(&self) -> Vec<StackEntry> {
        let Some(data) = &self.data else {
            return Vec::new();
        };
        let upstream = self
            .upstream
            .as_ref()
            .map(|check| upstream_entry(check, &data.listing.stacks, self.upstream_review));
        let count = data.operations.len() + data.recoverable_operations.len();
        let recovery = (count > 0).then(|| StackEntry {
            label: copy::stack_recovery_count(count),
            detail: String::new(),
            actions: vec![(
                StackAction::ToggleRecoveries,
                if self.show_recoveries {
                    copy::STACK_RECOVERY_HIDE.as_str()
                } else {
                    copy::STACK_RECOVERY_REVIEW.as_str()
                },
            )],
        });
        upstream.into_iter().chain(recovery).collect()
    }

    fn import_review_entries(&self) -> Vec<StackEntry> {
        let Some((index, offer)) = self
            .import_review
            .and_then(|index| self.imports.get(index).map(|offer| (index, offer)))
        else {
            return Vec::new();
        };
        let preview = &offer.preview;
        let count = note_entry(
            copy::stack_import_stacks(preview.stacks.len()),
            copy::STACK_IMPORT_HANDOFF_BANNER.to_owned(),
        );
        let note = (!preview.membership_choices.is_empty()).then(|| {
            note_entry(
                copy::stack_import_membership_note(distinct_branches(&preview.membership_choices)),
                String::new(),
            )
        });
        let choices = preview
            .membership_choices
            .iter()
            .enumerate()
            .map(|(position, choice)| membership_entry(position, choice));
        let frozen = (!preview.frozen_branches.is_empty()).then(|| {
            note_entry(
                copy::stack_import_frozen(preview.frozen_branches.len()),
                preview.frozen_branches.join(symbols::LIST_SEPARATOR),
            )
        });
        let mut seen: Vec<(&str, u64)> = Vec::new();
        let hints = preview.binding_hints.iter().filter_map(|hint| {
            let key = (hint.branch_name.as_str(), hint.change_request_number);
            (!seen.contains(&key)).then(|| {
                seen.push(key);
                note_entry(copy::stack_import_binding(key.0, key.1), String::new())
            })
        });
        let submit = import_summary_entry(
            offer,
            vec![
                (StackAction::Import(index), copy::STACK_ACTION_IMPORT.as_str()),
                (StackAction::CloseImportReview, copy::STACK_ACTION_DISMISS_IMPORT.as_str()),
            ],
        );
        std::iter::once(count)
            .chain(note)
            .chain(choices)
            .chain(frozen)
            .chain(hints)
            .chain([submit])
            .collect()
    }

    fn empty_state(&self, data: &StackPanelData) -> StackEmpty {
        let candidates = !data.listing.candidates.is_empty() || !data.remote.stacks.is_empty();
        let importable = self.visible_imports().any(|(_, offer)| !offer.preview.stacks.is_empty());
        StackEmpty {
            title: match candidates {
                true => copy::STACK_EMPTY_TITLE.as_str(),
                false => copy::STACK_EMPTY_HEADING.as_str(),
            },
            detail: match (candidates, importable) {
                (true, _) => copy::STACK_EMPTY_CANDIDATES_REASON.as_str(),
                (false, true) => copy::STACK_EMPTY_IMPORTABLE_REASON.as_str(),
                (false, false) => copy::STACK_EMPTY_REASON.as_str(),
            },
            can_import: importable,
        }
    }

    pub fn review_import(&mut self, index: usize) -> Result<(), StackRefusal> {
        self.imports.get(index).ok_or(StackRefusal::UnknownRow)?;
        self.import_review = Some(index);
        Ok(())
    }

    pub fn open_import(&mut self) -> Result<(), StackRefusal> {
        let index = self
            .visible_imports()
            .find(|(_, offer)| !offer.preview.stacks.is_empty())
            .map(|(index, _)| index)
            .ok_or(StackRefusal::NoImportable)?;
        self.review_import(index)
    }

    pub fn close_import_review(&mut self) {
        self.import_review = None;
    }

    pub fn toggle_membership(&mut self, position: usize) -> Result<(), StackRefusal> {
        let index = self.import_review.ok_or(StackRefusal::UnknownRow)?;
        let choice = self
            .imports
            .get_mut(index)
            .and_then(|offer| offer.preview.membership_choices.get_mut(position))
            .ok_or(StackRefusal::UnknownRow)?;
        choice.keep = match choice.keep {
            StackMembershipKeep::Existing => StackMembershipKeep::Imported,
            StackMembershipKeep::Imported => StackMembershipKeep::Existing,
        };
        Ok(())
    }

    pub fn imports_detected(&self) -> bool {
        self.imports_detected
    }

    pub fn forget_imports(&mut self) {
        self.imports_detected = false;
        self.import_review = None;
    }

    pub fn selected_id(&self) -> Option<String> {
        let selected = self.data.as_ref()?.selected.as_ref()?;
        Some(selected.id.as_str().to_owned())
    }

    pub fn renaming(&self) -> bool {
        self.renaming.is_some()
    }

    pub fn form_subject(&self) -> Option<String> {
        let id = self.renaming.as_ref()?;
        let stack = self.data.as_ref()?.listing.stacks.iter().find(|stack| stack.id == *id)?;
        Some(stack_label(stack))
    }

    pub fn owned_branches(&self) -> BTreeSet<&str> {
        self.data.iter().flat_map(|data| owned_branches(&data.listing.stacks)).collect()
    }

    pub fn open_rename(&mut self) -> Result<(), StackRefusal> {
        let stack = self.selected()?;
        let id = stack.id.clone();
        self.name_draft = stack.display_name.iter().cloned().collect();
        self.renaming = Some(id);
        Ok(())
    }

    pub fn close_form(&mut self) {
        self.name_draft.clear();
        self.renaming = None;
    }

    pub fn set_preview(&mut self, preview: StackPreview) {
        self.preview = Some(preview);
        self.mode = StackMode::Native;
        self.collapsed.clear();
    }

    pub fn clear_preview(&mut self) {
        self.clear_restack_preview();
        self.upstream = None;
    }

    pub fn clear_restack_preview(&mut self) {
        self.preview = None;
        self.submission = None;
        self.land_offer = None;
        self.landed = None;
    }

    pub fn toggle_draft(&mut self) {
        self.draft = !self.draft;
    }

    pub fn set_submission(&mut self, preview: StackSubmissionPreview) {
        self.submission = Some(preview);
    }

    pub fn set_upstream(&mut self, check: StackUpstreamMergeCheck) {
        self.upstream = Some(check);
        self.upstream_review = false;
        self.upstream_scan_rounds = self.pending_scan_rounds;
    }

    pub fn dismiss_upstream(&mut self) {
        self.upstream = None;
        self.upstream_review = false;
    }

    pub fn toggle_upstream_review(&mut self) {
        self.upstream_review = !self.upstream_review;
    }

    fn focused_index(&self, stack: &Stack) -> Option<usize> {
        let order = walk_order(stack);
        match &self.focus {
            Some(name) => order.into_iter().find(|index| stack.nodes[*index].branch_name == *name),
            None => order.last().copied(),
        }
    }

    pub fn focused_pull_request<'a>(
        &self,
        pull_requests: &'a [PullRequestRowView],
    ) -> Option<&'a PullRequestRowView> {
        let stack = self.selected().ok()?;
        let node = &stack.nodes[self.focused_index(stack)?];
        linked_pull_request(node, pull_requests)
    }

    pub fn focus_branch(&mut self, index: usize) -> Result<(), StackRefusal> {
        self.reveal(self.branch_name(index)?)
    }

    pub fn key_action(&self, key: SidebarKey) -> Option<StackAction> {
        let stack = self.selected().ok()?;
        let order = visible_order(stack, &self.collapsed);
        let current = self.focused_index(stack);
        let position = current.and_then(|index| order.iter().position(|row| *row == index));
        let branch = |index: usize| stack.nodes[index].branch_name.as_str();
        let folded = |index: usize| self.collapsed.iter().any(|lane| lane == branch(index));
        match (key, current?) {
            (SidebarKey::Move(movement), _) => {
                let target = cursor_target(movement, position, order.len())?;
                order.get(target).map(|index| StackAction::SelectBranch(*index))
            }
            (SidebarKey::Open, index) => {
                let summary = self
                    .data
                    .as_ref()?
                    .summaries
                    .iter()
                    .find(|row| row.branch_name == branch(index));
                checkout_action(summary, index)
            }
            (SidebarKey::Expand, index) if folded(index) => Some(StackAction::ToggleLane(index)),
            (SidebarKey::Expand, index) => {
                let children = primary_children(stack).remove(branch(index))?;
                let first = order.iter().find(|row| children.contains(&branch(**row)))?;
                Some(StackAction::SelectBranch(*first))
            }
            (SidebarKey::Collapse, index)
                if child_count(stack, branch(index)) > 1 && !folded(index) =>
            {
                Some(StackAction::ToggleLane(index))
            }
            (SidebarKey::Collapse, index) => {
                let parent = primary_parent(stack, branch(index))?;
                node_index(stack, &parent.parent_branch).map(StackAction::SelectBranch)
            }
        }
    }

    fn reveal(&mut self, name: String) -> Result<(), StackRefusal> {
        let children = primary_children(self.selected()?);
        let covering: Vec<String> = self
            .collapsed
            .iter()
            .filter(|lane| descendants(&children, lane.as_str()).contains(name.as_str()))
            .cloned()
            .collect();
        self.collapsed.retain(|lane| !covering.contains(lane));
        self.focus = Some(name);
        Ok(())
    }

    pub fn body(
        &self,
        now: i64,
        pull_requests: &[PullRequestRowView],
        pull_requests_linked: bool,
        trunk: Option<&str>,
    ) -> StackBody {
        let Some(data) = &self.data else {
            return StackBody::Idle;
        };
        if matches!(
            data.listing.discovery_state,
            shared_types::StackDiscoveryState::RepositoryUnavailable
        ) {
            return StackBody::Unavailable(RepositoryUnavailableReason::Missing);
        }
        let paused = self.latest_paused(data);
        let selected = paused.and_then(|operation| {
            selected_pause(operation, self.pause_choice.as_ref()).map(|pause| (operation, pause))
        });
        let candidate_total = data.listing.candidates.len() + data.remote.stacks.len();
        let mut sections = StackSections {
            stacks: self.stack_entries(data, pull_requests),
            operations: all_operations(data)
                .enumerate()
                .filter(|(_, operation)| !awaiting_clean_up(operation))
                .map(|(index, operation)| {
                    let expanded =
                        self.expanded_operations.iter().any(|id| id == operation.id.as_str()).then(
                            || {
                                data.restore_points
                                    .iter()
                                    .find(|point| point.operation_id == operation.id)
                                    .map(|point| restore_label(data, point))
                            },
                        );
                    operation_entry(index, operation, expanded)
                })
                .collect(),
            pauses: paused
                .into_iter()
                .flat_map(|operation| pause_entries(operation, self.pause_choice.as_ref()))
                .collect(),
            pause_detail: selected
                .into_iter()
                .flat_map(|(operation, pause)| {
                    let track = self.agent_track.as_ref().filter(|track| {
                        track.operation_id == operation.id.as_str()
                            && track.branch_name == pause.branch_name
                    });
                    pause_detail(operation, pause, self.reparent_offered(&pause.branch_name))
                        .into_iter()
                        .chain(agent_entries(self.agent_lane, track))
                })
                .collect(),
            steps: data.latest_operation.iter().flat_map(step_entries).collect(),
            clean_up: all_operations(data)
                .enumerate()
                .filter(|(_, operation)| awaiting_clean_up(operation))
                .map(|(index, operation)| StackEntry {
                    label: operation_kind_label(operation.kind).to_owned(),
                    detail: operation_state_label(&operation.state).to_owned(),
                    actions: vec![(
                        StackAction::Abort(index),
                        copy::STACK_ACTION_CLEAN_UP.as_str(),
                    )],
                })
                .collect(),
            candidates: data
                .listing
                .candidates
                .iter()
                .enumerate()
                .map(|(index, candidate)| {
                    candidate_row(index, candidate, &data.listing.stacks, trunk)
                })
                .chain(
                    data.remote.stacks.iter().enumerate().map(|(index, stack)| {
                        remote_candidate_row(index, stack, pull_requests, trunk)
                    }),
                )
                .take(if self.all_candidates { usize::MAX } else { CANDIDATE_VISIBLE_LIMIT })
                .collect(),
            candidate_total,
            candidate_overflow: self.candidate_overflow(candidate_total),
            rejected: data
                .listing
                .rejected
                .iter()
                .map(|rejection| StackEntry {
                    label: rejection.branch_names.join(symbols::LIST_SEPARATOR),
                    detail: rejection.reason.clone(),
                    actions: Vec::new(),
                })
                .collect(),
            empty: self.empty_state(data),
            import_review: self.import_review_entries(),
            restore_points: newest_restores(data)
                .into_iter()
                .take(self.visible_restores(data))
                .enumerate()
                .map(|(rank, (index, point))| {
                    let expanded =
                        self.expanded_restores.iter().any(|id| id == point.operation_id.as_str());
                    restore_entry(index, data, point, now, expanded, rank == 0)
                })
                .collect(),
            restore_overflow: self.restore_overflow(data),
            restores_loaded: self.restores_loaded,
            attention: self.attention(),
            recoveries: if self.show_recoveries { recovery_entries(data) } else { Vec::new() },
            show_recoveries: self.show_recoveries,
            ..StackSections::default()
        };
        if let Some(selected) = &data.selected {
            sections.mode = self.mode;
            sections.menu_open = self.menu_open;
            sections.out_of_sync = out_of_sync(data);
            sections.title = Some(self.title(selected, now));
            let scoped = self.preview.as_ref().map(|preview| scoped_preview(preview, selected));
            let shaped = match &scoped {
                Some(preview) => Cow::Owned(after_shape(selected, preview)),
                None => Cow::Borrowed(selected),
            };
            let (mut table, trunk_rail) = self.table_rows(
                data,
                &shaped,
                &self.collapsed,
                pull_requests,
                pull_requests_linked,
                trunk,
            );
            sections.overview = overview_groups(
                &self.table_rows(data, selected, &[], pull_requests, pull_requests_linked, trunk).0,
            );
            sections.inspector = self.inspector(data, selected);
            let (branches, branch_trunk_rail) = self.branch_entries(data, selected, trunk);
            sections.branch_trunk =
                Some(trunk_row(selected, trunk, branch_trunk_rail, branches.len()));
            sections.branches = branches;
            sections.can_preview = !selected.nodes.is_empty();
            sections.can_submit = self.submission.is_some();
            sections.draft = self.draft;
            sections.can_land = pull_requests_linked
                && selected.nodes.iter().any(|node| node.provider_binding.is_some());
            sections.can_continue_land = self.can_continue_land(selected);
            sections.can_stop_landing = self.can_stop_landing(&selected.id);
            sections.can_forget_landing = self.remembers(&selected.id);
            if let (true, Some(check)) = (self.upstream_review, &self.upstream) {
                (sections.upstream_matched, sections.upstream_unmatched) = merge_grids(check);
            }
            sections.trunk = Some(trunk_row(selected, trunk, trunk_rail, table.len()));
            if let Some(preview) = &scoped {
                for row in &mut table {
                    row.preview = Some(row_preview(preview, selected, &row.branch));
                }
                sections.preview_bar = Some(preview_bar(preview, selected));
            }
            sections.table = table;
        }
        if let Some(submission) = &self.submission {
            sections.submission = submission_grid(submission);
            sections.submission_projection = submission_projection(submission);
            sections.submission_actions = submission_actions(submission);
        }
        sections.land_dialog = self.land_dialog();
        StackBody::Sections(Box::new(sections))
    }

    fn title(&self, selected: &Stack, now: i64) -> StackTitle {
        let root = walk_order(selected)
            .last()
            .and_then(|index| fork_point(selected, &selected.nodes[*index].branch_name));
        StackTitle {
            name: stack_label(selected),
            provenance: provenance_chip(selected),
            updated: match self.refreshed_at {
                Some(at) => copy::stack_updated(relative_long(now, at)),
                None => copy::STACK_NEVER_REFRESHED.to_owned(),
            },
            subtitle: copy::stack_built_on(
                &selected.trunk_branch,
                selected.nodes.len(),
                root.as_deref(),
            ),
        }
    }

    fn table_rows(
        &self,
        data: &StackPanelData,
        selected: &Stack,
        collapsed: &[String],
        pull_requests: &[PullRequestRowView],
        pull_requests_linked: bool,
        trunk: Option<&str>,
    ) -> (Vec<StackTableRow>, RowRail) {
        let focused = self.focused_index(selected);
        let paused: Vec<&str> = data
            .operations
            .iter()
            .filter(|operation| operation.stack_id == selected.id)
            .flat_map(paused_pauses)
            .map(|pause| pause.branch_name.as_str())
            .collect();
        let children = primary_children(selected);
        let hidden = hidden_branches(selected, collapsed);
        let (nodes, edges, kept) = pruned(selected, &hidden);
        let (rails, trunk_rail) = stack_rails(&nodes, &edges, trunk);
        let mut numbers = vec![0; selected.nodes.len()];
        for (position, index) in
            stack_order(&selected.nodes, &selected.edges).into_iter().enumerate()
        {
            numbers[index] = selected.nodes.len() - position;
        }
        let table = rails
            .into_iter()
            .map(|(visible_index, rail)| {
                let index = kept[visible_index];
                let node = &selected.nodes[index];
                let below = descendants(&children, node.branch_name.as_str()).len();
                let folded = collapsed.contains(&node.branch_name);
                let outcome = node_outcome(data, &node.branch_name);
                let summary = node_summary(data, &node.branch_name);
                let linked = linked_pull_request(node, pull_requests);
                StackTableRow {
                    number: numbers[index].to_string(),
                    rail,
                    title: layer_title(node, summary),
                    branch: node.branch_name.clone(),
                    here: summary.is_some_and(|summary| summary.checked_out),
                    pull_request: pull_request_pill(node, summary),
                    linked: linked.cloned(),
                    preview_submission: (pull_requests_linked
                        && linked.is_none()
                        && node.provider_binding.is_none())
                    .then_some(StackAction::PreviewSubmission),
                    show_pull_request: shown_pull_request(node, summary),
                    ci: match linked.and_then(linked_ci) {
                        Some(linked_chip) => linked_chip,
                        None => ci_cell(summary),
                    },
                    sync: match self.land_state_chip(&selected.id, &node.branch_name) {
                        Some(landing) => landing,
                        None => sync_chip(outcome),
                    },
                    focused: focused == Some(index),
                    paused: paused.contains(&node.branch_name.as_str()),
                    select: StackAction::SelectBranch(index),
                    fold: (folded || child_count(selected, &node.branch_name) > 1).then(|| {
                        StackFold {
                            collapsed: folded,
                            toggle: StackAction::ToggleLane(index),
                            hidden: copy::stack_folded(below),
                        }
                    }),
                    preview: None,
                }
            })
            .collect();
        (table, trunk_rail)
    }

    fn inspector(&self, data: &StackPanelData, selected: &Stack) -> Option<StackInspector> {
        let index = self.focused_index(selected)?;
        let node = &selected.nodes[index];
        let summary = node_summary(data, &node.branch_name);
        let reconciled = node_outcome(data, &node.branch_name);
        let mut fields = vec![InspectorField {
            label: copy::STACK_FIELD_STATE,
            value: sync_chip(reconciled).label,
            copy: None,
        }];
        let mut push = |label: ::texts::Text, value: Option<String>| {
            fields.extend(value.map(|value| InspectorField { label, value, copy: None }));
        };
        push(
            copy::STACK_FIELD_FROZEN,
            selected
                .frozen_branches
                .contains(&node.branch_name)
                .then(|| copy::STACK_FROZEN_VALUE.to_owned()),
        );
        push(
            copy::STACK_FIELD_PARENT,
            Some(match primary_parent(selected, &node.branch_name) {
                Some(edge) => edge.parent_branch.clone(),
                None => selected.trunk_branch.clone(),
            }),
        );
        push(copy::STACK_FIELD_FORK_POINT, fork_point(selected, &node.branch_name));
        push(copy::STACK_FIELD_TIP, Some(short_oid(&node.tip_oid)));
        push(
            copy::STACK_FIELD_CHILDREN,
            Some(child_count(selected, &node.branch_name).to_string()),
        );
        push(
            copy::STACK_FIELD_DESCENDANTS,
            Some(
                descendants(&primary_children(selected), node.branch_name.as_str())
                    .len()
                    .to_string(),
            ),
        );
        push(
            copy::STACK_FIELD_BASE,
            node.provider_binding.as_ref().map(|binding| binding.target_branch.clone()),
        );
        push(
            copy::STACK_FIELD_AHEAD_BEHIND,
            summary.map(|summary| copy::stack_ahead_behind_compact(summary.ahead, summary.behind)),
        );
        Some(StackInspector {
            title: layer_title(node, summary),
            branch: node.branch_name.clone(),
            gate: join_gate(selected, &node.branch_name, reconciled),
            pull_request: match &node.provider_binding {
                Some(binding) => copy::stack_pull_request_line(binding.change_request_number),
                None => copy::STACK_NO_PULL_REQUEST_YET.to_owned(),
            },
            checkout: checkout_action(summary, index),
            open_pull_request: node
                .provider_binding
                .is_some()
                .then_some(StackAction::OpenPullRequest(index)),
            fields,
        })
    }

    fn stack_entries(
        &self,
        data: &StackPanelData,
        pull_requests: &[PullRequestRowView],
    ) -> Vec<StackCard> {
        let selected = data.selected.as_ref().map(|stack| stack.id.as_str());
        data.listing
            .stacks
            .iter()
            .enumerate()
            .map(|(index, stack)| {
                let chosen = selected == Some(stack.id.as_str());
                let linked: Vec<&PullRequestRowView> = stack
                    .nodes
                    .iter()
                    .filter_map(|node| linked_pull_request(node, pull_requests))
                    .collect();
                StackCard {
                    name: stack_label(stack),
                    detail: copy::stack_layers_on(stack.nodes.len(), &stack.trunk_branch),
                    status: latest_operation(data, stack).map(operation_status),
                    sync: chosen.then(|| sync_summary(data)).flatten(),
                    ci: aggregate_ci(&linked),
                    pull_requests: linked.into_iter().cloned().collect(),
                    selected: chosen,
                    action: StackAction::Select(index),
                }
            })
            .collect()
    }

    fn branch_entries(
        &self,
        data: &StackPanelData,
        selected: &Stack,
        trunk: Option<&str>,
    ) -> (Vec<StackBranchRow>, RowRail) {
        let focused = self.focused_index(selected);
        let (rails, trunk_rail) = stack_rails(&selected.nodes, &selected.edges, trunk);
        let rows = rails
            .into_iter()
            .map(|(index, rail)| {
                let node = &selected.nodes[index];
                let summary = node_summary(data, &node.branch_name);
                let outcome = node_outcome(data, &node.branch_name);
                let locatable = summary.is_some_and(|summary| {
                    summary.tip_oid.is_some() && summary.unavailable.is_none()
                });
                let listed = summary.is_some_and(|summary| !summary.commits.is_empty());
                let expanded = self.expanded.contains(&node.branch_name);
                let mut actions: Vec<_> = checkout_action(summary, index)
                    .map(|action| (action, copy::STACK_ACTION_CHECKOUT.as_str()))
                    .into_iter()
                    .collect();
                let resolvable = matches!(outcome, Some(StackNodeOutcome::Conflicted))
                    && self.latest_paused(data).is_some_and(|operation| {
                        paused_pauses(operation)
                            .iter()
                            .any(|pause| pause.branch_name == node.branch_name)
                    });
                if resolvable {
                    actions.push((
                        StackAction::ResolveBranch(index),
                        copy::STACK_ACTION_RESOLVE.as_str(),
                    ));
                }
                if matches!(outcome, Some(StackNodeOutcome::ParentMerged { .. })) {
                    actions.push((
                        StackAction::CheckUpstream,
                        copy::STACK_ACTION_REVIEW_MERGE.as_str(),
                    ));
                }
                if tip_adoptable(summary, outcome) {
                    actions.push((
                        StackAction::AdoptTip(index),
                        copy::STACK_ACTION_ADOPT_TIP.as_str(),
                    ));
                } else if rewritten_tip(node, summary).is_some() {
                    actions.push((
                        StackAction::AdoptTip(index),
                        copy::STACK_ACTION_ADOPT_REWRITTEN.as_str(),
                    ));
                }
                if locatable {
                    actions
                        .push((StackAction::History(index), copy::STACK_ACTION_HISTORY.as_str()));
                }
                if locatable && summary.is_some_and(|summary| summary.base_oid.is_some()) {
                    actions.push((
                        StackAction::OpenDiff(index),
                        copy::STACK_ACTION_OPEN_DIFF.as_str(),
                    ));
                }
                if node.provider_binding.is_some() {
                    actions.push((
                        StackAction::OpenPullRequest(index),
                        copy::STACK_ACTION_OPEN_PR.as_str(),
                    ));
                }
                actions.push((StackAction::CopyName(index), copy::STACK_ACTION_COPY_NAME.as_str()));
                if listed {
                    actions.push((
                        StackAction::ToggleCommits(index),
                        if expanded {
                            copy::STACK_ACTION_HIDE_COMMITS.as_str()
                        } else {
                            copy::STACK_ACTION_SHOW_COMMITS.as_str()
                        },
                    ));
                }
                let commits = match summary {
                    Some(summary) if expanded => summary
                        .commits
                        .iter()
                        .enumerate()
                        .map(|(position, commit)| StackCommitLine {
                            oid: commit.oid.clone(),
                            short_oid: short_oid(&commit.oid),
                            subject: commit.subject.clone(),
                            action: StackAction::HistoryCommit(index, position),
                        })
                        .collect(),
                    _ => Vec::new(),
                };
                let focused = focused == Some(index);
                StackBranchRow {
                    label: node.branch_name.clone(),
                    detail: branch_detail(summary),
                    chips: branch_chips(node, summary, outcome),
                    actions: if focused { actions } else { Vec::new() },
                    focused,
                    select: StackAction::SelectBranch(index),
                    rail,
                    commits,
                    more_commits: expanded
                        && summary.is_some_and(|summary| summary.commits_truncated),
                }
            })
            .collect();
        (rows, trunk_rail)
    }

    pub fn toggle_commits(&mut self, index: usize) -> Result<(), StackRefusal> {
        let name = self.branch_name(index)?;
        toggle_member(&mut self.expanded, name);
        Ok(())
    }

    pub fn toggle_restore(&mut self, index: usize) -> Result<(), StackRefusal> {
        let id = self
            .data
            .as_ref()
            .and_then(|data| data.restore_points.get(index))
            .ok_or(StackRefusal::UnknownRow)?
            .operation_id
            .as_str()
            .to_owned();
        toggle_member(&mut self.expanded_restores, id);
        Ok(())
    }

    pub fn toggle_restore_overflow(&mut self) {
        self.all_restores = !self.all_restores;
    }

    pub fn toggle_menu(&mut self) {
        self.menu_open = !self.menu_open;
    }

    pub fn close_menu(&mut self) {
        self.menu_open = false;
    }

    pub fn toggle_candidate_overflow(&mut self) {
        self.all_candidates = !self.all_candidates;
    }

    pub fn toggle_recoveries(&mut self) {
        self.show_recoveries = !self.show_recoveries;
    }

    pub fn toggle_operation(&mut self, index: usize) -> Result<(), StackRefusal> {
        let id = self.operation(index)?.id.as_str().to_owned();
        toggle_member(&mut self.expanded_operations, id);
        Ok(())
    }

    pub fn toggle_lane(&mut self, index: usize) -> Result<(), StackRefusal> {
        let name = self.branch_name(index)?;
        toggle_member(&mut self.collapsed, name.clone());
        let stack = self.selected()?;
        let focus_hidden = self
            .focus
            .as_ref()
            .is_some_and(|focus| hidden_branches(stack, &self.collapsed).contains(focus));
        if focus_hidden {
            self.focus = Some(name);
        }
        Ok(())
    }

    fn visible_restores(&self, data: &StackPanelData) -> usize {
        if self.all_restores { data.restore_points.len() } else { RESTORE_POINT_VISIBLE_LIMIT }
    }

    fn candidate_overflow(&self, total: usize) -> Option<String> {
        (total > CANDIDATE_VISIBLE_LIMIT).then(|| match self.all_candidates {
            true => copy::SHOW_FEWER.to_owned(),
            false => copy::show_all(total),
        })
    }

    fn restore_overflow(&self, data: &StackPanelData) -> Option<String> {
        (data.restore_points.len() > RESTORE_POINT_VISIBLE_LIMIT).then(|| {
            if self.all_restores {
                copy::SHOW_FEWER.to_owned()
            } else {
                copy::show_all(data.restore_points.len())
            }
        })
    }

    pub fn history_oid(&self, index: usize, commit: Option<usize>) -> Result<String, StackRefusal> {
        let summary = self.summary_for(index)?;
        match commit {
            Some(position) => summary
                .commits
                .get(position)
                .map(|commit| commit.oid.clone())
                .ok_or(StackRefusal::UnknownRow),
            None => summary.tip_oid.clone().ok_or(StackRefusal::UnknownRow),
        }
    }

    fn node(&self, index: usize) -> Result<&StackNode, StackRefusal> {
        self.selected()?.nodes.get(index).ok_or(StackRefusal::UnknownRow)
    }

    fn summary_for(&self, index: usize) -> Result<&StackBranchSummary, StackRefusal> {
        let name = &self.node(index)?.branch_name;
        self.data.as_ref().and_then(|data| node_summary(data, name)).ok_or(StackRefusal::UnknownRow)
    }

    pub fn diff_oids(&self, index: usize) -> Result<(String, String), StackRefusal> {
        let summary = self.summary_for(index)?;
        match (&summary.base_oid, &summary.tip_oid, summary.unavailable) {
            (Some(base), Some(tip), None) => Ok((base.clone(), tip.clone())),
            _ => Err(StackRefusal::NoDiff),
        }
    }

    pub fn branch_name(&self, index: usize) -> Result<String, StackRefusal> {
        Ok(self.node(index)?.branch_name.clone())
    }

    pub fn adopt_tip_plan(&self, index: usize) -> Result<StackPlan, StackRefusal> {
        let node = self.node(index)?;
        let summary = self.summary_for(index)?;
        let outcome = self.data.as_ref().and_then(|data| node_outcome(data, &node.branch_name));
        if !tip_adoptable(Some(summary), outcome) {
            return Err(StackRefusal::NoAdoptableTip);
        }
        let tip = summary.tip_oid.clone().ok_or(StackRefusal::NoAdoptableTip)?;
        let mut stack = self.selected()?.clone();
        stack.nodes.get_mut(index).ok_or(StackRefusal::UnknownRow)?.tip_oid = tip;
        Ok(StackPlan::AdoptTip(stack))
    }

    pub fn request_adopt_rewritten(&mut self, index: Option<usize>) -> bool {
        let (Some(data), Ok(stack)) = (&self.data, self.selected()) else { return false };
        let mut asked = false;
        let mut rewrites = Vec::new();
        let mut lines = Vec::new();
        for (position, node) in stack.nodes.iter().enumerate() {
            let summary = node_summary(data, &node.branch_name);
            let Some(tip) = rewritten_tip(node, summary) else { continue };
            asked |= index.is_none_or(|index| index == position);
            lines.push(copy::stack_rewritten_line(
                &node.branch_name,
                &short_oid(&node.tip_oid),
                &short_oid(tip),
            ));
            rewrites.push(AdoptedRewrite {
                branch_name: node.branch_name.clone(),
                confirmed_tip: Some(tip.clone()),
            });
        }
        if asked {
            let stack = Box::new(stack.clone());
            self.pending = Some(Pending::AdoptRewritten(stack, rewrites, lines.join("\n")));
        }
        asked
    }

    pub fn pull_request_number(&self, index: usize) -> Result<u64, StackRefusal> {
        let binding = self.node(index)?.provider_binding.as_ref();
        binding.map(|binding| binding.change_request_number).ok_or(StackRefusal::NoPullRequest)
    }

    pub fn focused_pull_request_number(&self, rows: &[PullRequestRowView]) -> Option<u64> {
        self.focused_pull_request(rows).map(|row| row.number)
    }

    pub fn selection_for(&self, index: usize) -> Result<String, StackRefusal> {
        let data = self.data.as_ref().ok_or(StackRefusal::NoSelection)?;
        let stack = data.listing.stacks.get(index).ok_or(StackRefusal::UnknownRow)?;
        Ok(stack.id.as_str().to_owned())
    }

    pub(super) fn selected(&self) -> Result<&Stack, StackRefusal> {
        self.data.as_ref().and_then(|data| data.selected.as_ref()).ok_or(StackRefusal::NoSelection)
    }

    fn operation(&self, index: usize) -> Result<&StackOperation, StackRefusal> {
        self.data
            .as_ref()
            .and_then(|data| all_operations(data).nth(index))
            .ok_or(StackRefusal::UnknownRow)
    }

    pub fn confirmation(&self) -> Option<ManagementConfirmation> {
        match self.pending.as_ref()? {
            Pending::Apply(stack, preview) => Some(ManagementConfirmation {
                title: copy::STACK_CONFIRM_APPLY_TITLE.as_str(),
                warning: copy::STACK_CONFIRM_APPLY_WARNING.as_str(),
                confirm: apply_label(preview).as_str(),
                subject: stack_label(stack),
            }),
            Pending::Abort(id) => Some(ManagementConfirmation {
                title: copy::STACK_CONFIRM_ABORT_TITLE.as_str(),
                warning: copy::STACK_CONFIRM_ABORT_WARNING.as_str(),
                confirm: copy::STACK_ACTION_ABORT.as_str(),
                subject: id.clone(),
            }),
            Pending::Submit(preview) => Some(ManagementConfirmation {
                title: copy::STACK_CONFIRM_SUBMIT_TITLE.as_str(),
                warning: copy::STACK_CONFIRM_SUBMIT_WARNING.as_str(),
                confirm: copy::STACK_ACTION_SUBMIT.as_str(),
                subject: self.submit_subject(preview),
            }),
            Pending::AdoptRewritten(_, _, subject) => Some(ManagementConfirmation {
                title: copy::STACK_CONFIRM_ADOPT_REWRITTEN_TITLE.as_str(),
                warning: copy::STACK_CONFIRM_ADOPT_REWRITTEN_WARNING.as_str(),
                confirm: copy::STACK_ACTION_ADOPT_REWRITTEN.as_str(),
                subject: subject.clone(),
            }),
            Pending::MarkMerged { subject, .. } => Some(ManagementConfirmation {
                title: copy::STACK_CONFIRM_MARK_MERGED_TITLE.as_str(),
                warning: copy::STACK_CONFIRM_MARK_MERGED_WARNING.as_str(),
                confirm: copy::STACK_ACTION_MARK_MERGED.as_str(),
                subject: subject.clone(),
            }),
            Pending::Import(tool, preview) => Some(ManagementConfirmation {
                title: copy::STACK_CONFIRM_IMPORT_TITLE.as_str(),
                warning: copy::STACK_CONFIRM_IMPORT_WARNING.as_str(),
                confirm: copy::STACK_IMPORTS.as_str(),
                subject: copy::stack_import_subject(
                    &copy::stack_import_label(*tool),
                    preview.stacks.len(),
                    &moved_branches(preview),
                ),
            }),
            Pending::RefreshCheckout(_, label) => Some(ManagementConfirmation {
                title: copy::STACK_ACTION_REFRESH_CHECKOUT.as_str(),
                warning: copy::STACK_CONFIRM_REFRESH_WARNING.as_str(),
                confirm: copy::STACK_CONFIRM_REFRESH.as_str(),
                subject: label.clone(),
            }),
            Pending::Restore(_, label) => Some(ManagementConfirmation {
                title: copy::STACK_CONFIRM_RESTORE_TITLE.as_str(),
                warning: copy::STACK_CONFIRM_RESTORE_WARNING.as_str(),
                confirm: copy::STACK_ACTION_RESTORE.as_str(),
                subject: label.clone(),
            }),
        }
    }

    fn submit_subject(&self, preview: &StackSubmissionPreview) -> String {
        match (&preview.root_branch, self.selected()) {
            (Some(root), _) => root.clone(),
            (None, Ok(stack)) => stack_label(stack),
            (None, Err(_)) => copy::stack_branch_count(preview.layers_bottom_to_top.len()),
        }
    }

    pub fn cancel_label(&self) -> &'static str {
        match self.pending {
            Some(Pending::RefreshCheckout(..)) => copy::STACK_CONFIRM_REFRESH_CANCEL.as_str(),
            _ => copy::CANCEL.as_str(),
        }
    }

    pub fn cancel(&mut self) {
        self.pending = None;
    }

    pub fn confirm(&mut self) -> Option<StackPlan> {
        match self.pending.take()? {
            Pending::Apply(stack, preview) => Some(StackPlan::Apply(*stack, preview)),
            Pending::Abort(id) => Some(StackPlan::Abort(id)),
            Pending::Restore(id, _) => Some(StackPlan::Restore(id)),
            Pending::RefreshCheckout(id, _) => Some(StackPlan::RefreshCheckout(id)),
            Pending::Submit(preview) => {
                let submission = ConfirmedSubmission {
                    preview: *preview,
                    lfs_allowed: Vec::new(),
                    draft: self.draft,
                };
                Some(StackPlan::Submit(Box::new(submission)))
            }
            Pending::Import(tool, preview) => Some(StackPlan::Import(tool, preview)),
            Pending::AdoptRewritten(stack, rewrites, _) => {
                Some(StackPlan::AdoptRewritten(stack, rewrites))
            }
            Pending::MarkMerged { stack_id, branch_name, .. } => {
                Some(StackPlan::MarkMerged { stack_id, branch_name })
            }
        }
    }

    pub fn request_apply(&mut self) -> Result<(), StackRefusal> {
        let preview = self.preview.clone().ok_or(StackRefusal::NoPreview)?;
        let stack = self.selected()?.clone();
        self.pending = Some(Pending::Apply(Box::new(stack), Box::new(preview)));
        Ok(())
    }

    pub fn request_submit(&mut self) -> Result<(), StackRefusal> {
        let preview = self.submission.clone().ok_or(StackRefusal::NoSubmission)?;
        self.pending = Some(Pending::Submit(Box::new(preview)));
        Ok(())
    }

    pub fn request_import(&mut self, index: usize) -> Result<(), StackRefusal> {
        let offer = self.imports.get(index).ok_or(StackRefusal::UnknownRow)?;
        self.pending = Some(Pending::Import(offer.tool, Box::new(offer.preview.clone())));
        Ok(())
    }

    pub fn recover_plan(&self, index: usize) -> Result<StackPlan, StackRefusal> {
        let operation = self.operation(index)?;
        Ok(StackPlan::RecoverSubmission(operation.stack_id.as_str().to_owned()))
    }

    pub fn request_abort(&mut self, index: usize) -> Result<(), StackRefusal> {
        let id = self.operation(index)?.id.as_str().to_owned();
        self.pending = Some(Pending::Abort(id));
        Ok(())
    }

    pub fn request_refresh_checkout(&mut self, index: usize) -> Result<(), StackRefusal> {
        let data = self.data.as_ref().ok_or(StackRefusal::NoSelection)?;
        let point = data.restore_points.get(index).ok_or(StackRefusal::UnknownRow)?;
        self.pending = Some(Pending::RefreshCheckout(
            point.operation_id.as_str().to_owned(),
            restore_label(data, point),
        ));
        Ok(())
    }

    pub fn request_restore(&mut self, index: usize) -> Result<(), StackRefusal> {
        let data = self.data.as_ref().ok_or(StackRefusal::NoSelection)?;
        let point = data.restore_points.get(index).ok_or(StackRefusal::UnknownRow)?;
        if let StackRestorePointStatus::Refused { reason } = &point.status {
            return Err(StackRefusal::RestoreRefused(*reason));
        }
        self.pending = Some(Pending::Restore(
            point.operation_id.as_str().to_owned(),
            restore_label(data, point),
        ));
        Ok(())
    }

    pub fn preview_plan(&self) -> Result<StackPlan, StackRefusal> {
        Ok(StackPlan::Preview(self.selected()?.clone(), None))
    }

    pub fn preview_submission_of(&mut self, stack_id: String) {
        self.preview_target = Some((stack_id, StackFollowUp::Submission));
    }

    pub fn preview_restack_of(&mut self, stack_id: String) {
        self.preview_target = Some((stack_id, StackFollowUp::Restack));
    }

    pub fn wanted_stack_id(&self) -> Option<String> {
        self.preview_target.as_ref().map(|(id, _)| id.clone()).or_else(|| self.selected_id())
    }

    pub fn take_preview_request(&mut self) -> Option<Result<StackPlan, StackRefusal>> {
        let (target, follow_up) = self.preview_target.take()?;
        (self.selected_id() == Some(target)).then(|| match follow_up {
            StackFollowUp::Submission => self.submission_plan(),
            StackFollowUp::Restack => self.preview_plan(),
        })
    }

    pub fn submission_plan(&self) -> Result<StackPlan, StackRefusal> {
        Ok(StackPlan::PreviewSubmission(self.selected()?.id.clone(), None))
    }

    pub fn submit_subtree_plan(&self) -> Result<StackPlan, StackRefusal> {
        let stack = self.selected()?;
        let index = self.focused_index(stack).ok_or(StackRefusal::UnknownRow)?;
        Ok(StackPlan::PreviewSubmission(
            stack.id.clone(),
            Some(stack.nodes[index].branch_name.clone()),
        ))
    }

    pub fn upstream_plan(&mut self) -> Result<StackPlan, StackRefusal> {
        let plan = self.scan_plan(0)?;
        self.pending_scan_rounds = 0;
        Ok(plan)
    }

    pub fn continue_upstream_plan(&mut self) -> Result<StackPlan, StackRefusal> {
        let rounds = self.upstream_scan_rounds.saturating_add(1);
        let plan = self.scan_plan(rounds)?;
        self.pending_scan_rounds = rounds;
        Ok(plan)
    }

    fn scan_plan(&self, rounds: usize) -> Result<StackPlan, StackRefusal> {
        let data = self.data.as_ref().ok_or(StackRefusal::NoSelection)?;
        let start = STACK_UPSTREAM_MERGE_SCAN_LIMIT.saturating_mul(rounds);
        let end = start.saturating_add(STACK_UPSTREAM_MERGE_SCAN_LIMIT);
        Ok(StackPlan::CheckUpstream(
            data.listing.stacks.clone(),
            data.summaries.clone(),
            start..end,
        ))
    }

    pub fn upstream_stack_id(&self) -> Result<String, StackRefusal> {
        let banner = self
            .upstream
            .as_ref()
            .and_then(|check| check.banner.as_ref())
            .ok_or(StackRefusal::NoUpstream)?;
        Ok(banner.plan.stack_id.clone())
    }

    pub fn reparent_plan(&self) -> Result<StackPlan, StackRefusal> {
        let banner = self
            .upstream
            .as_ref()
            .and_then(|check| check.banner.as_ref())
            .ok_or(StackRefusal::NoUpstream)?;
        Ok(StackPlan::Reparent(Box::new(banner.plan.clone())))
    }

    pub fn subtree_plan(&self) -> Result<StackPlan, StackRefusal> {
        let stack = self.selected()?;
        let index = self.focused_index(stack).ok_or(StackRefusal::UnknownRow)?;
        Ok(StackPlan::Preview(stack.clone(), Some(stack.nodes[index].branch_name.clone())))
    }

    pub fn continue_plan(&self, index: usize) -> Result<StackPlan, StackRefusal> {
        let operation = self.operation(index)?;
        let branch_name =
            paused_branch(operation, self.pause_choice.as_ref()).ok_or(StackRefusal::NoPause)?;
        Ok(StackPlan::Continue { operation_id: operation.id.as_str().to_owned(), branch_name })
    }

    pub fn skip_plan(&self, index: usize) -> Result<StackPlan, StackRefusal> {
        let operation = self.operation(index)?;
        let branch_name =
            paused_branch(operation, self.pause_choice.as_ref()).ok_or(StackRefusal::NoPause)?;
        Ok(StackPlan::Skip { operation_id: operation.id.as_str().to_owned(), branch_name })
    }

    pub fn adopt_plan(&self, index: usize) -> Result<StackPlan, StackRefusal> {
        let candidate = self
            .data
            .as_ref()
            .and_then(|data| data.listing.candidates.get(index))
            .ok_or(StackRefusal::UnknownRow)?;
        let into_stack_id = match candidate.overlapping_stack_ids.as_slice() {
            [] => None,
            [target] => Some(target.as_str().to_owned()),
            _ => return Err(StackRefusal::AmbiguousAdopt),
        };
        Ok(StackPlan::Adopt(candidate.stack.id.as_str().to_owned(), into_stack_id))
    }

    fn remote_stack(&self, index: usize) -> Result<(&str, &RemoteStack), StackRefusal> {
        let remote = &self.data.as_ref().ok_or(StackRefusal::UnknownRow)?.remote;
        let name = remote.remote_name.as_deref().ok_or(StackRefusal::UnknownRow)?;
        let stack = remote.stacks.get(index).ok_or(StackRefusal::UnknownRow)?;
        Ok((name, stack))
    }

    pub fn remote_checkout_plan(&self, index: usize) -> Result<StackPlan, StackRefusal> {
        let (remote_name, stack) = self.remote_stack(index)?;
        let tip = stack.branches.last().ok_or(StackRefusal::UnknownRow)?;
        Ok(StackPlan::CheckoutRemote {
            remote_name: remote_name.to_owned(),
            branch_name: tip.branch_name.clone(),
        })
    }

    pub fn remote_adopt_plan(&self, index: usize) -> Result<StackPlan, StackRefusal> {
        let (remote_name, stack) = self.remote_stack(index)?;
        Ok(StackPlan::AdoptRemote {
            remote_name: remote_name.to_owned(),
            branches: stack.branches.iter().map(|branch| branch.branch_name.clone()).collect(),
        })
    }

    pub fn rename_plan(&self) -> Result<StackPlan, StackRefusal> {
        let id = self.renaming.as_ref().ok_or(StackRefusal::NoSelection)?;
        let stack = self
            .data
            .as_ref()
            .and_then(|data| data.listing.stacks.iter().find(|stack| stack.id == *id))
            .ok_or(StackRefusal::UnknownRow)?
            .clone();
        let name = self.name_draft.trim();
        if name.is_empty() {
            return Err(StackRefusal::Rename);
        }
        Ok(StackPlan::Rename(stack, name.to_owned()))
    }
}
