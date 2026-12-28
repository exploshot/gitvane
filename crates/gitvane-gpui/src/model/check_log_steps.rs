use shared_types::ci_runs::{CiRunState, CiStep};

use crate::model::{CheckLogLine, CheckLogLineKind};

const RUN_GROUP_OPENER: &str = "Run ";
const PLAIN_OPENERS: [&str; 2] = ["Post job cleanup.", "Cleaning up orphan processes"];

struct RanStep {
    index: usize,
    started_at: i64,
    finished_at: Option<i64>,
}

fn opens_step(line: &CheckLogLine) -> bool {
    line.spans.first().is_some_and(|span| match line.kind {
        CheckLogLineKind::GroupStart => span.text.starts_with(RUN_GROUP_OPENER),
        _ => PLAIN_OPENERS.iter().any(|opener| span.text.starts_with(opener)),
    })
}

pub fn assign_log_steps(lines: &[CheckLogLine], steps: &[CiStep]) -> Vec<Option<usize>> {
    let ran: Vec<RanStep> = steps
        .iter()
        .enumerate()
        .filter(|(_, step)| step.state != CiRunState::Skipped)
        .filter_map(|(index, step)| {
            let finished_at = step.finished_at;
            step.started_at.map(|started_at| RanStep { index, started_at, finished_at })
        })
        .collect();
    let mut current: Option<usize> = None;
    let mut used = false;
    let mut last = None;
    lines
        .iter()
        .map(|line| {
            let member = line.group.is_some() && line.kind != CheckLogLineKind::GroupStart;
            let Some(at) = line.at.filter(|_| !member) else {
                return last;
            };
            loop {
                let next = current.map_or(0, |current| current + 1);
                let Some(step) = ran.get(next).filter(|step| step.started_at <= at) else {
                    break;
                };
                let done = current
                    .and_then(|current| ran.get(current))
                    .is_none_or(|current| current.finished_at.is_some_and(|end| at > end));
                if !(done || used && opens_step(line)) {
                    break;
                }
                current = Some(next);
                used = false;
                if step.finished_at.is_none() {
                    break;
                }
            }
            let over = current.is_some_and(|current| current + 1 == ran.len())
                && ran.last().and_then(|step| step.finished_at).is_some_and(|end| at > end);
            last = current
                .filter(|_| !over)
                .and_then(|current| ran.get(current))
                .map(|step| step.index);
            used |= last.is_some();
            last
        })
        .collect()
}
