use shared_errors::{Error, Result};
use shared_types::{ReviewRelationEvidence, ReviewRelationKind, ReviewRole};

use crate::graph::{NodeFacts, RelationGraph};
use crate::tokens::path_stem;

const UNNAMED_CONTEXT: &str = "this change";
const SINGULAR_HUNK: &str = "hunk";
const PLURAL_HUNKS: &str = "hunks";
const SINGULAR_FILE: &str = "file";
const PLURAL_FILES: &str = "files";
const SINGLE: u32 = 1;

fn invalid(reason: impl Into<String>) -> Error {
    Error::Validation { reason: reason.into() }
}

fn hunk_noun(count: u32) -> &'static str {
    match count == SINGLE {
        true => SINGULAR_HUNK,
        false => PLURAL_HUNKS,
    }
}

fn file_noun(count: u32) -> &'static str {
    match count == SINGLE {
        true => SINGULAR_FILE,
        false => PLURAL_FILES,
    }
}

fn basename(path: &str) -> &str {
    match path.rsplit_once('/') {
        Some((_, name)) => name,
        None => path,
    }
}

fn context_of(facts: &NodeFacts) -> &str {
    match facts.function_context.as_deref() {
        Some(context) => context,
        None => match basename(&facts.path) {
            "" => UNNAMED_CONTEXT,
            name => name,
        },
    }
}

fn strongest_incoming(
    graph: &RelationGraph,
    index: usize,
    kind: ReviewRelationKind,
) -> Result<Option<(usize, ReviewRelationEvidence)>> {
    let best = graph
        .incoming(index)?
        .iter()
        .filter(|edge| edge.kind == kind)
        .max_by_key(|edge| (edge.weight, std::cmp::Reverse(edge.target)));
    match best {
        Some(edge) => {
            let evidence = graph.evidence_for(edge.target, index, kind)?.clone();
            Ok(Some((edge.target, evidence)))
        }
        None => Ok(None),
    }
}

fn defined_symbol(graph: &RelationGraph, index: usize) -> Result<Option<(String, u32)>> {
    Ok(graph
        .symbols(index)?
        .iter()
        .max_by_key(|(symbol, count)| (**count, std::cmp::Reverse((*symbol).clone())))
        .map(|(symbol, count)| (symbol.clone(), *count)))
}

pub(crate) fn node_title(graph: &RelationGraph, index: usize) -> Result<String> {
    let facts = graph.facts(index)?;
    if let Some((symbol, dependents)) = defined_symbol(graph, index)? {
        let noun = hunk_noun(dependents);
        return Ok(format!("Defines {symbol} - used by {dependents} changed {noun}"));
    }
    if let Some((source, ReviewRelationEvidence::SharedSymbol { symbol })) =
        strongest_incoming(graph, index, ReviewRelationKind::SymbolDefUse)?
    {
        let origin = basename(&graph.facts(source)?.path).to_string();
        return Ok(format!("Calls {symbol}, defined in {origin}"));
    }
    if let Some((_, ReviewRelationEvidence::PathAffinity { .. })) =
        strongest_incoming(graph, index, ReviewRelationKind::TestSubject)?
    {
        let subject = path_stem(&facts.path)
            .ok_or_else(|| invalid("review test subject path has no stem"))?
            .to_string();
        return Ok(format!("Covers {subject}"));
    }
    if let Some((_, ReviewRelationEvidence::ImportSpecifier { specifier })) =
        strongest_incoming(graph, index, ReviewRelationKind::ModuleImport)?
    {
        return Ok(format!("Imports {specifier}"));
    }
    if let Some((source, _)) = strongest_incoming(graph, index, ReviewRelationKind::GeneratedFrom)?
    {
        let origin = basename(&graph.facts(source)?.path).to_string();
        return Ok(format!("Regenerated from {origin}"));
    }
    let configuration_consumer =
        strongest_incoming(graph, index, ReviewRelationKind::ConfigConsumer)?;
    let configuration_consumer = match configuration_consumer {
        Some(relation) => Some(relation),
        None if facts.file_index != index => {
            strongest_incoming(graph, facts.file_index, ReviewRelationKind::ConfigConsumer)?
        }
        None => None,
    };
    if let Some((source, _)) = configuration_consumer {
        let origin = basename(&graph.facts(source)?.path).to_string();
        return Ok(format!("Consumes configuration from {origin}"));
    }
    let additions = facts.additions;
    let deletions = facts.deletions;
    let context = context_of(facts).to_string();
    Ok(format!("+{additions}/-{deletions} lines in {context}"))
}

pub(crate) fn node_explanation(graph: &RelationGraph, index: usize) -> Result<String> {
    let facts = graph.facts(index)?;
    let role = graph.role(index)?;
    let context = context_of(facts).to_string();
    let explanation = match role {
        ReviewRole::Contract => {
            let dependents = u32::try_from(
                graph
                    .outgoing(index)?
                    .iter()
                    .filter(|edge| edge.kind != ReviewRelationKind::SiblingPath)
                    .count(),
            )
            .map_err(|_| invalid("review explanation fan out overflowed"))?;
            let noun = hunk_noun(dependents);
            format!("Read {context} first: {dependents} changed {noun} depend on it.")
        }
        ReviewRole::Core => {
            format!("{context} both consumes and exposes changed behavior.")
        }
        ReviewRole::Caller => {
            let sources = u32::try_from(
                graph
                    .incoming(index)?
                    .iter()
                    .filter(|edge| edge.kind != ReviewRelationKind::SiblingPath)
                    .count(),
            )
            .map_err(|_| invalid("review explanation fan in overflowed"))?;
            let noun = hunk_noun(sources);
            format!("{context} follows {sources} changed {noun} it depends on.")
        }
        ReviewRole::Test => {
            format!("{context} states the expected behavior of the change.")
        }
        ReviewRole::Derived => {
            format!("{context} is derived output; confirm it matches its source.")
        }
        ReviewRole::Isolated => {
            let changed = facts.changed_lines;
            format!("{context} has no relation to the rest of the change ({changed} lines).")
        }
    };
    Ok(explanation)
}

pub(crate) fn branch_explanation(
    graph: &RelationGraph,
    child: usize,
    parent: usize,
    kind: Option<ReviewRelationKind>,
) -> Result<String> {
    let parent_name = basename(&graph.facts(parent)?.path).to_string();
    let parent_context = context_of(graph.facts(parent)?).to_string();
    let explanation = match kind {
        Some(ReviewRelationKind::SymbolDefUse) => {
            match graph.evidence_for(parent, child, ReviewRelationKind::SymbolDefUse)? {
                ReviewRelationEvidence::SharedSymbol { symbol } => {
                    format!("Uses {symbol} as changed above.")
                }
                _ => return Err(invalid("review branch evidence does not match its relation")),
            }
        }
        Some(ReviewRelationKind::ModuleImport) => {
            match graph.evidence_for(parent, child, ReviewRelationKind::ModuleImport)? {
                ReviewRelationEvidence::ImportSpecifier { specifier } => {
                    format!("Imports {specifier} from the change above.")
                }
                _ => return Err(invalid("review branch evidence does not match its relation")),
            }
        }
        Some(ReviewRelationKind::TestSubject) => {
            format!("Covers the behavior changed in {parent_name}.")
        }
        Some(ReviewRelationKind::GeneratedFrom) => {
            format!("Regenerated from {parent_name}.")
        }
        Some(ReviewRelationKind::ConfigConsumer) => {
            format!("Consumes the configuration changed in {parent_name}.")
        }
        Some(ReviewRelationKind::SiblingPath) => {
            format!("Sits beside {parent_name} with no other relation.")
        }
        None => format!("Read after {parent_context}; no direct relation was found."),
    };
    Ok(explanation)
}

fn stack_anchor(graph: &RelationGraph, members: &[usize]) -> Result<Option<(usize, String, u32)>> {
    let mut best: Option<(usize, String, u32)> = None;
    for index in members {
        let Some((symbol, dependents)) = defined_symbol(graph, *index)? else {
            continue;
        };
        let candidate = (*index, symbol, dependents);
        best = Some(match best {
            Some(current)
                if (current.2, std::cmp::Reverse(current.0))
                    >= (candidate.2, std::cmp::Reverse(candidate.0)) =>
            {
                current
            }
            Some(_) | None => candidate,
        });
    }
    Ok(best)
}

pub(crate) fn stack_title(
    graph: &RelationGraph,
    members: &[usize],
    shared_prefix: Option<&str>,
) -> Result<(String, String)> {
    let count = u32::try_from(members.len())
        .map_err(|_| invalid("review stack member count overflowed"))?;
    if let Some((index, symbol, dependents)) = stack_anchor(graph, members)? {
        let origin = basename(&graph.facts(index)?.path).to_string();
        let noun = file_noun(count);
        return Ok((
            format!("{symbol} and its {dependents} consumers"),
            format!("Start at {origin}, then read the {count} related {noun} in order."),
        ));
    }
    if let Some(prefix) = shared_prefix.filter(|prefix| !prefix.is_empty()) {
        let noun = file_noun(count);
        return Ok((
            format!("{prefix} ({count} related {noun})"),
            format!("These {count} {noun} change together under {prefix}."),
        ));
    }
    let leader = graph.facts(*members.first().ok_or_else(|| invalid("review stack is empty"))?)?;
    let name = basename(&leader.path).to_string();
    let noun = file_noun(count);
    Ok((
        format!("{name} and {count} related {noun}"),
        format!("These {count} {noun} share changed symbols."),
    ))
}
