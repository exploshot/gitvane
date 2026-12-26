use std::collections::BTreeSet;

use shared_types::agent_runtime::AgentRunId;
use shared_types::companion::{CompanionCapability, CompanionOutcome, CompanionWorkNote};

fn outcome_number(outcome: &CompanionOutcome) -> u8 {
    match outcome {
        CompanionOutcome::Started => 0,
        CompanionOutcome::Done => 1,
        CompanionOutcome::Failed { .. } => 2,
        CompanionOutcome::Noted { .. } => 3,
        CompanionOutcome::RunStarted { .. } => 4,
        CompanionOutcome::FlowStarted { .. } => 5,
    }
}

#[test]
fn every_right_keeps_its_stored_number() {
    use CompanionCapability::{
        CancelRuns, ChangeRepository, DecideApprovals, DecideToolCalls, ManagePullRequests,
        MergePullRequests, OverwriteRemote, ReadToolOutput, RewriteRepository, StartAgents,
        SteerRuns, SubmitReviews, SyncRepository, WriteIssues, WriteReviews,
    };
    let stored = [
        DecideApprovals,
        CancelRuns,
        SteerRuns,
        SubmitReviews,
        ReadToolOutput,
        DecideToolCalls,
        WriteReviews,
        ManagePullRequests,
        MergePullRequests,
        WriteIssues,
        ChangeRepository,
        SyncRepository,
        RewriteRepository,
        StartAgents,
        OverwriteRemote,
    ];
    assert_eq!(BTreeSet::from(stored), BTreeSet::from(CompanionCapability::ALL));
    for (number, right) in (0_u8..).zip(stored) {
        assert_eq!(postcard::to_allocvec(&right).unwrap(), [number], "{right:?}");
    }
}

#[test]
fn every_outcome_and_note_of_the_action_log_keeps_its_stored_number() {
    let outcomes = [
        CompanionOutcome::Started,
        CompanionOutcome::Done,
        CompanionOutcome::Failed { code: String::new() },
        CompanionOutcome::Noted { note: CompanionWorkNote::PushedWithoutUpstream },
        CompanionOutcome::RunStarted { run_id: AgentRunId::generate().unwrap() },
        CompanionOutcome::FlowStarted { execution: String::new() },
    ];
    for outcome in outcomes {
        let number = postcard::to_allocvec(&outcome).unwrap().first().copied();
        assert_eq!(number, Some(outcome_number(&outcome)), "{outcome:?}");
    }
    let notes = [
        CompanionWorkNote::PushedWithoutUpstream,
        CompanionWorkNote::SwitchedStashKept,
        CompanionWorkNote::HookReported,
        CompanionWorkNote::SwitchedStashEntryKept,
    ];
    for (number, note) in (0_u8..).zip(notes) {
        assert_eq!(postcard::to_allocvec(&note).unwrap(), [number], "{note:?}");
    }
}
