use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};

use git2::{ErrorCode, Oid, Repository};
use sha2::{Digest, Sha256};
use shared_errors::{Error, StackRejection};
use shared_types::{
    ForeignStackTool, STACK_SCHEMA_VERSION, Stack, StackEdge, StackForeignSnapshot, StackId,
    StackImportBindingHint, StackImportPreview, StackImportRecord, StackMembershipChoice,
    StackMembershipKeep, StackNode, StackProvenance, StackUnimportableItem,
    StackUnimportableReason,
};

use super::{ForeignBranch, ForeignFork, ForeignRead, ForeignStack, StackImportPlan, tool_label};
use crate::ref_prefixes::LOCAL_BRANCH_REF_PREFIX;
use crate::repository::git_err;
use crate::stack_graph::{CommitAncestry, rejected, validate_stack, validate_stack_membership};
use crate::stack_repository::StackRepository;
use crate::validation::is_canonical_oid_hex;
use crate::validation::local_branch_name_is_valid;

const OPERATION: &str = "stack_interop";
const IMPORTED_STACK_ID_PREFIX: &str = "imported-";
const FIELD_SEPARATOR: [u8; 1] = [0];
const DIGEST_ENCODING_REASON: &str = "foreign stack state could not be encoded for its digest";
const DUPLICATE_BRANCH_REASON: &str = "foreign stack lists the same branch more than once";
const EXISTING_STACK_MISSING_REASON: &str =
    "membership choice names a stack that is not among the existing stacks";

struct AssembledStack {
    nodes: Vec<StackNode>,
    edges: Vec<StackEdge>,
    frozen_branches: Vec<String>,
}

struct AssemblyOutcome {
    unimportable: Vec<StackUnimportableItem>,
    binding_hints: Vec<StackImportBindingHint>,
    frozen_branches: Vec<String>,
}

type ChoiceKey = (String, StackId, StackId);
type ParentLinks<'a> = BTreeSet<(&'a str, bool)>;

pub(crate) fn build_preview(
    repository: &StackRepository,
    read: ForeignRead,
    repository_identity: &str,
    existing_stacks: &[Stack],
    imported_at_unix_ms: i64,
) -> Result<StackImportPreview, Error> {
    let digest = foreign_state_digest(&read)?;
    let ForeignRead { detection, stacks: foreign_stacks, skipped } = read;
    let label = tool_label(detection.tool);
    let snapshot = StackForeignSnapshot {
        tool: detection.tool,
        location: detection.location,
        detected_format: detection.format,
        detected_version: detection.version,
        digest,
    };
    let record = StackImportRecord { snapshot: snapshot.clone(), imported_at_unix_ms };
    let shared = shared_branches(&foreign_stacks);
    let mut outcome = AssemblyOutcome {
        unimportable: skipped,
        binding_hints: Vec::new(),
        frozen_branches: Vec::new(),
    };
    outcome.unimportable.extend(shared.iter().map(|branch_name| StackUnimportableItem {
        branch_name: branch_name.clone(),
        parent_branch: shared_branch_parent(&foreign_stacks, branch_name),
        reason: StackUnimportableReason::BranchInSeveralStacks,
    }));
    let mut stacks = Vec::new();
    for foreign in &foreign_stacks {
        let assembled = assemble_stack(repository, foreign, &shared, &mut outcome)?;
        let Some(root) = assembled.nodes.first() else {
            continue;
        };
        let stack = Stack {
            id: imported_stack_id(label, repository_identity, &foreign.trunk, &root.branch_name),
            repository_identity: repository_identity.to_string(),
            trunk_branch: foreign.trunk.clone(),
            display_name: None,
            schema_version: STACK_SCHEMA_VERSION,
            provenance: StackProvenance::Imported { record: record.clone() },
            nodes: assembled.nodes,
            edges: assembled.edges,
            native_chain_overrides: Vec::new(),
            frozen_branches: assembled.frozen_branches,
        };
        validate_stack(&stack, repository)?;
        stacks.push(stack);
    }
    let mut membership_choices = membership_choices(&stacks, existing_stacks);
    membership_choices.retain(|choice| {
        !outcome.unimportable.iter().any(|item| item.branch_name == choice.branch_name)
    });
    Ok(StackImportPreview {
        snapshot,
        stacks,
        unimportable: outcome.unimportable,
        membership_choices,
        binding_hints: outcome.binding_hints,
        frozen_branches: outcome.frozen_branches,
    })
}

pub(crate) fn same_preview(rebuilt: &StackImportPreview, previewed: &StackImportPreview) -> bool {
    rebuilt.snapshot == previewed.snapshot
        && rebuilt.unimportable == previewed.unimportable
        && rebuilt.binding_hints == previewed.binding_hints
        && rebuilt.frozen_branches == previewed.frozen_branches
        && rebuilt.stacks.len() == previewed.stacks.len()
        && rebuilt.stacks.iter().zip(&previewed.stacks).all(|(one, two)| same_graph(one, two))
}

pub(crate) fn build_plan(
    repository: &StackRepository,
    rebuilt: StackImportPreview,
    existing_stacks: &[Stack],
    choices: &[StackMembershipChoice],
    imported_at_unix_ms: i64,
) -> Result<StackImportPlan, Error> {
    let keep_by_choice =
        answered_choices(rebuilt.snapshot.tool, &rebuilt.membership_choices, choices)?;
    let mut imported_stacks: Vec<Stack> = rebuilt
        .stacks
        .into_iter()
        .map(|imported| match existing_stacks.iter().find(|stack| stack.id == imported.id) {
            Some(existing) => merged_stack(existing, &imported, &keep_by_choice),
            None => imported,
        })
        .collect();
    let mut touched_existing: BTreeMap<StackId, Stack> = BTreeMap::new();
    for ((branch_name, existing_id, imported_id), keep) in &keep_by_choice {
        if existing_id == imported_id {
            continue;
        }
        match keep {
            StackMembershipKeep::Existing => {
                for stack in imported_stacks.iter_mut().filter(|stack| &stack.id == imported_id) {
                    remove_branch(stack, branch_name);
                }
            }
            StackMembershipKeep::Imported => {
                if let Some(merged) =
                    imported_stacks.iter_mut().find(|stack| &stack.id == existing_id)
                {
                    remove_branch(merged, branch_name);
                    continue;
                }
                let stack = match touched_existing.entry(existing_id.clone()) {
                    Entry::Occupied(touched) => touched.into_mut(),
                    Entry::Vacant(untouched) => {
                        let Some(stack) =
                            existing_stacks.iter().find(|stack| &stack.id == existing_id)
                        else {
                            return Err(Error::Validation {
                                reason: EXISTING_STACK_MISSING_REASON.to_string(),
                            });
                        };
                        untouched.insert(stack.clone())
                    }
                };
                remove_branch(stack, branch_name);
            }
        }
    }
    let existing_ids: BTreeSet<&StackId> = existing_stacks.iter().map(|stack| &stack.id).collect();
    let mut emptied_existing_stack_ids = Vec::new();
    let (retained, emptied): (Vec<Stack>, Vec<Stack>) =
        imported_stacks.into_iter().partition(|stack| !stack.nodes.is_empty());
    emptied_existing_stack_ids.extend(
        emptied
            .into_iter()
            .map(|stack| stack.id)
            .filter(|stack_id| existing_ids.contains(stack_id)),
    );
    let imported_stacks = retained;
    let mut rewritten_existing_stacks = Vec::new();
    for (stack_id, stack) in touched_existing {
        if stack.nodes.is_empty() {
            emptied_existing_stack_ids.push(stack_id);
        } else {
            rewritten_existing_stacks.push(stack);
        }
    }
    for stack in imported_stacks.iter().chain(&rewritten_existing_stacks) {
        validate_stack(stack, repository)?;
    }
    let replaced_ids: BTreeSet<&StackId> = imported_stacks
        .iter()
        .chain(&rewritten_existing_stacks)
        .map(|stack| &stack.id)
        .chain(&emptied_existing_stack_ids)
        .collect();
    let mut resulting: Vec<Stack> =
        existing_stacks.iter().filter(|stack| !replaced_ids.contains(&stack.id)).cloned().collect();
    resulting.extend(rewritten_existing_stacks.iter().cloned());
    resulting.extend(imported_stacks.iter().cloned());
    validate_stack_membership(&resulting)?;
    Ok(StackImportPlan {
        record: StackImportRecord { snapshot: rebuilt.snapshot, imported_at_unix_ms },
        imported_stacks,
        rewritten_existing_stacks,
        emptied_existing_stack_ids,
    })
}

fn shared_branch_parent(foreign_stacks: &[ForeignStack], branch_name: &str) -> Option<String> {
    let parents: BTreeSet<&String> = foreign_stacks
        .iter()
        .flat_map(|stack| &stack.branches)
        .filter(|branch| branch.name == branch_name)
        .map(|branch| &branch.parent)
        .collect();
    if parents.len() != 1 {
        return None;
    }
    parents.into_iter().next().cloned()
}

fn shared_branches(foreign_stacks: &[ForeignStack]) -> BTreeSet<String> {
    let mut stack_count_by_branch: BTreeMap<&str, usize> = BTreeMap::new();
    for foreign in foreign_stacks {
        let names: BTreeSet<&str> =
            foreign.branches.iter().map(|branch| branch.name.as_str()).collect();
        for name in names {
            let count = stack_count_by_branch.entry(name).or_default();
            *count = count.saturating_add(1);
        }
    }
    stack_count_by_branch
        .into_iter()
        .filter(|(_, count)| *count > 1)
        .map(|(name, _)| name.to_string())
        .collect()
}

fn assemble_stack(
    repository: &StackRepository,
    foreign: &ForeignStack,
    shared: &BTreeSet<String>,
    outcome: &mut AssemblyOutcome,
) -> Result<AssembledStack, Error> {
    let git = repository.git_repository();
    let trunk_tip = trunk_tip(git, foreign)?;
    let mut listed: BTreeSet<&str> = BTreeSet::new();
    let mut accepted_tips: BTreeMap<&str, Oid> = BTreeMap::new();
    let mut assembled =
        AssembledStack { nodes: Vec::new(), edges: Vec::new(), frozen_branches: Vec::new() };
    for branch in &foreign.branches {
        let parent_listed = listed.contains(branch.parent.as_str());
        if !listed.insert(branch.name.as_str()) {
            return Err(Error::Validation { reason: DUPLICATE_BRANCH_REASON.to_string() });
        }
        if shared.contains(&branch.name) {
            continue;
        }
        let parent_tip = if branch.parent == foreign.trunk {
            trunk_tip
        } else {
            accepted_tips.get(branch.parent.as_str()).copied()
        };
        match placed_branch(repository, foreign, branch, parent_listed, parent_tip)? {
            Ok((tip, fork)) => {
                accepted_tips.insert(branch.name.as_str(), tip);
                assembled.nodes.push(StackNode {
                    branch_name: branch.name.clone(),
                    tip_oid: tip.to_string(),
                    provider_binding: None,
                });
                assembled.edges.push(StackEdge {
                    child_branch: branch.name.clone(),
                    parent_branch: branch.parent.clone(),
                    fork_oid: fork.to_string(),
                    primary: true,
                });
                accepted_hints(branch, outcome);
                if branch.frozen {
                    assembled.frozen_branches.push(branch.name.clone());
                }
            }
            Err(reason) => outcome.unimportable.push(StackUnimportableItem {
                branch_name: branch.name.clone(),
                parent_branch: Some(branch.parent.clone()),
                reason,
            }),
        }
    }
    Ok(assembled)
}

fn accepted_hints(branch: &ForeignBranch, outcome: &mut AssemblyOutcome) {
    for number in &branch.change_request_numbers {
        let hint = StackImportBindingHint {
            branch_name: branch.name.clone(),
            change_request_number: *number,
        };
        if !outcome.binding_hints.contains(&hint) {
            outcome.binding_hints.push(hint);
        }
    }
    if branch.frozen {
        outcome.frozen_branches.push(branch.name.clone());
    }
}

fn placed_branch(
    repository: &StackRepository,
    foreign: &ForeignStack,
    branch: &ForeignBranch,
    parent_listed: bool,
    parent_tip: Option<Oid>,
) -> Result<Result<(Oid, Oid), StackUnimportableReason>, Error> {
    let git = repository.git_repository();
    if !branch_name_valid(&branch.name)? {
        return Ok(Err(StackUnimportableReason::BranchNameInvalid));
    }
    let parent_is_trunk = branch.parent == foreign.trunk;
    if branch.name == foreign.trunk || !(parent_is_trunk || parent_listed) {
        return Ok(Err(StackUnimportableReason::ShapeUnsupported));
    }
    let Some(tip) = local_branch_tip(git, &branch.name)? else {
        return Ok(Err(StackUnimportableReason::BranchMissing));
    };
    let Some(parent_tip) = parent_tip else {
        return Ok(Err(StackUnimportableReason::ParentMissing));
    };
    let fork = match &branch.fork {
        ForeignFork::Recorded(recorded) => {
            if !is_canonical_oid_hex(recorded) {
                return Ok(Err(StackUnimportableReason::ForkNotAncestor));
            }
            if !repository.is_ancestor(recorded, &tip.to_string())? {
                return Ok(Err(StackUnimportableReason::ForkNotAncestor));
            }
            crate::validation::parse_repository_oid(git, recorded)
                .map_err(|err| git_err(OPERATION, err))?
        }
        ForeignFork::MergeBase => match git.merge_base(tip, parent_tip) {
            Ok(fork) => fork,
            Err(err) if err.code() == ErrorCode::NotFound => {
                return Ok(Err(StackUnimportableReason::ForkNotAncestor));
            }
            Err(err) => return Err(git_err(OPERATION, err)),
        },
        ForeignFork::Missing => return Ok(Err(StackUnimportableReason::ForkMissing)),
    };
    Ok(Ok((tip, fork)))
}

fn trunk_tip(git: &Repository, foreign: &ForeignStack) -> Result<Option<Oid>, Error> {
    if !branch_name_valid(&foreign.trunk)? {
        return Ok(None);
    }
    if let Some(tip) = local_branch_tip(git, &foreign.trunk)? {
        return Ok(Some(tip));
    }
    match &foreign.trunk_fallback_ref {
        Some(fallback_ref) => reference_tip(git, fallback_ref),
        None => Ok(None),
    }
}

fn branch_name_valid(name: &str) -> Result<bool, Error> {
    if name.bytes().any(|byte| byte.is_ascii_control()) {
        return Ok(false);
    }
    local_branch_name_is_valid(name).map_err(|err| git_err(OPERATION, err))
}

fn local_branch_tip(git: &Repository, branch_name: &str) -> Result<Option<Oid>, Error> {
    reference_tip(git, &format!("{LOCAL_BRANCH_REF_PREFIX}{branch_name}"))
}

fn reference_tip(git: &Repository, ref_name: &str) -> Result<Option<Oid>, Error> {
    let reference = match git.find_reference(ref_name) {
        Ok(reference) => reference,
        Err(err) if err.code() == ErrorCode::NotFound => return Ok(None),
        Err(err) => return Err(git_err(OPERATION, err)),
    };
    Ok(Some(reference.peel_to_commit().map_err(|err| git_err(OPERATION, err))?.id()))
}

fn foreign_state_digest(read: &ForeignRead) -> Result<String, Error> {
    let encoded = serde_json::to_vec(read)
        .map_err(|err| Error::Validation { reason: format!("{DIGEST_ENCODING_REASON}: {err}") })?;
    Ok(hex(&Sha256::digest(&encoded)))
}

fn hash_field(hasher: &mut Sha256, bytes: &[u8]) {
    hasher.update(bytes);
    hasher.update(FIELD_SEPARATOR);
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn imported_stack_id(
    tool_label: &str,
    repository_identity: &str,
    trunk_branch: &str,
    root_branch: &str,
) -> StackId {
    let mut hasher = Sha256::new();
    for field in [tool_label, repository_identity, trunk_branch, root_branch] {
        hash_field(&mut hasher, field.as_bytes());
    }
    StackId::new(format!("{IMPORTED_STACK_ID_PREFIX}{}", hex(&hasher.finalize())))
}

fn membership_choices(
    imported_stacks: &[Stack],
    existing_stacks: &[Stack],
) -> Vec<StackMembershipChoice> {
    let mut choices = Vec::new();
    for imported in imported_stacks {
        if let Some(existing) = existing_stacks.iter().find(|stack| stack.id == imported.id) {
            for branch_name in diverging_branches(existing, imported) {
                choices.push(kept_existing(branch_name, &imported.id, &imported.id));
            }
        }
        for node in &imported.nodes {
            for existing in existing_stacks {
                let conflicting = existing.repository_identity == imported.repository_identity
                    && existing.id != imported.id
                    && existing.nodes.iter().any(|other| other.branch_name == node.branch_name);
                if conflicting {
                    choices.push(kept_existing(
                        node.branch_name.clone(),
                        &existing.id,
                        &imported.id,
                    ));
                }
            }
        }
    }
    choices
}

fn kept_existing(
    branch_name: String,
    existing_stack_id: &StackId,
    imported_stack_id: &StackId,
) -> StackMembershipChoice {
    StackMembershipChoice {
        branch_name,
        existing_stack_id: existing_stack_id.clone(),
        imported_stack_id: imported_stack_id.clone(),
        keep: StackMembershipKeep::Existing,
    }
}

fn diverging_branches(existing: &Stack, imported: &Stack) -> Vec<String> {
    let names: BTreeSet<&str> = existing
        .nodes
        .iter()
        .chain(&imported.nodes)
        .map(|node| node.branch_name.as_str())
        .collect();
    names
        .into_iter()
        .filter(|name| parent_links(existing, name) != parent_links(imported, name))
        .map(str::to_string)
        .collect()
}

fn parent_links<'a>(stack: &'a Stack, branch_name: &str) -> Option<ParentLinks<'a>> {
    if !stack.nodes.iter().any(|node| node.branch_name == branch_name) {
        return None;
    }
    Some(
        stack
            .edges
            .iter()
            .filter(|edge| edge.child_branch == branch_name)
            .map(|edge| (edge.parent_branch.as_str(), edge.primary))
            .collect(),
    )
}

fn merged_stack(
    existing: &Stack,
    imported: &Stack,
    keep_by_choice: &BTreeMap<ChoiceKey, StackMembershipKeep>,
) -> Stack {
    let mut merged = existing.clone();
    merged.provenance = imported.provenance.clone();
    for node in &imported.nodes {
        let choice = (node.branch_name.clone(), imported.id.clone(), imported.id.clone());
        if merged.nodes.iter().any(|existing_node| existing_node.branch_name == node.branch_name)
            && !keep_by_choice.contains_key(&choice)
        {
            sync_frozen_branch(&mut merged, imported, &node.branch_name);
        }
    }
    for ((branch_name, existing_id, imported_id), keep) in keep_by_choice {
        let answers_merge = existing_id == &imported.id && imported_id == &imported.id;
        if answers_merge && *keep == StackMembershipKeep::Imported {
            replace_branch(&mut merged, imported, branch_name);
        }
    }
    merged
}

fn replace_branch(stack: &mut Stack, imported: &Stack, branch_name: &str) {
    let Some(imported_node) = imported.nodes.iter().find(|node| node.branch_name == branch_name)
    else {
        remove_branch(stack, branch_name);
        return;
    };
    stack.edges.retain(|edge| edge.child_branch != branch_name);
    sync_frozen_branch(stack, imported, branch_name);
    stack.native_chain_overrides.retain(|chain_override| {
        chain_override.fork_branch != branch_name
            && chain_override.native_child_branch != branch_name
    });
    match stack.nodes.iter_mut().find(|node| node.branch_name == branch_name) {
        Some(node) => *node = imported_node.clone(),
        None => stack.nodes.push(imported_node.clone()),
    }
    stack
        .edges
        .extend(imported.edges.iter().filter(|edge| edge.child_branch == branch_name).cloned());
}

fn sync_frozen_branch(stack: &mut Stack, imported: &Stack, branch_name: &str) {
    stack.frozen_branches.retain(|name| name != branch_name);
    if imported.frozen_branches.iter().any(|name| name == branch_name) {
        stack.frozen_branches.push(branch_name.to_string());
    }
}

fn answered_choices(
    tool: ForeignStackTool,
    offered: &[StackMembershipChoice],
    answered: &[StackMembershipChoice],
) -> Result<BTreeMap<ChoiceKey, StackMembershipKeep>, Error> {
    let label = tool_label(tool);
    let offered_keys: BTreeSet<ChoiceKey> = offered.iter().map(choice_key).collect();
    let mut keep_by_choice = BTreeMap::new();
    for choice in answered {
        let key = choice_key(choice);
        if !offered_keys.contains(&key) {
            return Err(rejected(StackRejection::ForeignMembershipChoiceUnoffered {
                tool: label.to_string(),
                branch_name: choice.branch_name.clone(),
            }));
        }
        if keep_by_choice.insert(key, choice.keep).is_some() {
            return Err(rejected(StackRejection::ForeignMembershipChoiceDuplicated {
                tool: label.to_string(),
                branch_name: choice.branch_name.clone(),
            }));
        }
    }
    if let Some((branch_name, _, _)) =
        offered_keys.iter().find(|key| !keep_by_choice.contains_key(*key))
    {
        return Err(rejected(StackRejection::ForeignMembershipChoiceUnanswered {
            tool: label.to_string(),
            branch_name: branch_name.clone(),
        }));
    }
    Ok(keep_by_choice)
}

fn choice_key(choice: &StackMembershipChoice) -> ChoiceKey {
    (choice.branch_name.clone(), choice.existing_stack_id.clone(), choice.imported_stack_id.clone())
}

fn same_graph(one: &Stack, two: &Stack) -> bool {
    one.id == two.id
        && one.repository_identity == two.repository_identity
        && one.trunk_branch == two.trunk_branch
        && one.schema_version == two.schema_version
        && one.nodes == two.nodes
        && one.edges == two.edges
        && one.native_chain_overrides == two.native_chain_overrides
        && one.frozen_branches == two.frozen_branches
}

fn remove_branch(stack: &mut Stack, branch_name: &str) {
    stack.nodes.retain(|node| node.branch_name != branch_name);
    stack.frozen_branches.retain(|name| name != branch_name);
    let removed_parents: Vec<StackEdge> =
        stack.edges.iter().filter(|edge| edge.child_branch == branch_name).cloned().collect();
    let mut edges: Vec<StackEdge> = Vec::new();
    for edge in stack.edges.iter().filter(|edge| edge.child_branch != branch_name) {
        if edge.parent_branch != branch_name {
            merge_edge(&mut edges, edge.clone());
            continue;
        }
        for removed_parent in &removed_parents {
            merge_edge(
                &mut edges,
                StackEdge {
                    child_branch: edge.child_branch.clone(),
                    parent_branch: removed_parent.parent_branch.clone(),
                    fork_oid: edge.fork_oid.clone(),
                    primary: edge.primary && removed_parent.primary,
                },
            );
        }
    }
    stack.edges = edges;
    stack.native_chain_overrides.retain(|chain_override| {
        chain_override.fork_branch != branch_name
            && chain_override.native_child_branch != branch_name
    });
}

fn merge_edge(edges: &mut Vec<StackEdge>, edge: StackEdge) {
    let listed = edges.iter_mut().find(|listed| {
        listed.child_branch == edge.child_branch && listed.parent_branch == edge.parent_branch
    });
    match listed {
        Some(listed) => listed.primary = listed.primary || edge.primary,
        None => edges.push(edge),
    }
}
