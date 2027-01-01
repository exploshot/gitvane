use super::KEPT_NOTHING;

use git_engine::AgentWorktreeHoldings;

pub fn kept_holds(holds: AgentWorktreeHoldings) -> String {
    let counted = |count: usize, text: fn(usize) -> String| (count > 0).then(|| text(count));
    let held = [
        counted(holds.commits, super::common_count_one_commit_other_commits),
        counted(holds.files, super::agent_kept_files),
        counted(holds.ignored, super::agent_kept_ignored),
        holds.nested.then(|| super::AGENT_KEPT_NESTED.to_owned()),
        holds.operation.then(|| super::AGENT_KEPT_OPERATION.to_owned()),
    ]
    .into_iter()
    .flatten()
    .reduce(super::agent_kept_and);
    match held {
        None => KEPT_NOTHING.to_owned(),
        Some(held) => super::agent_kept_only_here(held),
    }
}
