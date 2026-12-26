use gpui::prelude::*;
use gpui::{AnyElement, Div, SharedString, div};

use crate::atoms::{ActionHandler, action_click, muted_text, press_if, stepper};
use crate::copy;
use crate::model::{AgentCleanup, CleanupAction, HISTORY_DAY_MS, run_started_label};
use crate::molecules::{
    SettingRowMeta, action_row, setting_row_frame, settings_group, settings_groups,
};

fn number(
    id: &'static str,
    label: &'static str,
    value: i64,
    step: fn(bool) -> CleanupAction,
    on_action: &ActionHandler<CleanupAction>,
) -> AnyElement {
    let press = |up| press_if(true, action_click(on_action, step(up)));
    let control = stepper(id, div().child(value.to_string()), None, (press(false), press(true)));
    let meta = SettingRowMeta {
        label: label.into(),
        help: SharedString::default(),
        tag: None,
        modified: false,
        stacked: false,
    };
    setting_row_frame(id.to_owned(), meta, control.into_any_element(), None).into_any_element()
}

fn kept_rows(cleanup: &AgentCleanup, on_action: &ActionHandler<CleanupAction>) -> Vec<AnyElement> {
    let rows = cleanup.kept.iter().map(|kept| {
        let size = match cleanup.sizes.get(&kept.run_id) {
            None => copy::KEPT_MEASURING.to_owned(),
            Some(None) => copy::KEPT_SIZE_UNKNOWN.to_owned(),
            Some(Some(bytes)) => copy::discard_row_size(*bytes),
        };
        let age = run_started_label(kept.updated_at_ms, cleanup.loaded_at_seconds);
        let changes = if kept.dirty { copy::KEPT_CHANGES } else { copy::KEPT_CLEAN };
        let held = if kept.in_use { Some(copy::KEPT_IN_USE) } else { None };
        let detail: Vec<&str> = [size.as_str(), &age, changes].into_iter().chain(held).collect();
        let mut actions = vec![(CleanupAction::Open(kept.run_id), copy::KEPT_OPEN)];
        if !kept.in_use {
            actions.push((CleanupAction::AskDiscard(kept.run_id), copy::KEPT_DISCARD));
        }
        let id = format!("kept-worktree-{}", kept.run_id);
        let key = id.clone();
        action_row(
            id,
            &kept.path.display().to_string(),
            &detail.join(copy::DOT_SEPARATOR),
            &actions,
            move |label| SharedString::from(format!("{key}-{label}")),
            on_action,
            true,
        )
        .into_any_element()
    });
    let empty = cleanup.kept.is_empty().then(|| muted_text(copy::KEPT_EMPTY).into_any_element());
    rows.chain(empty).collect()
}

pub fn agent_cleanup_group(
    cleanup: &AgentCleanup,
    on_action: &ActionHandler<CleanupAction>,
) -> Option<Div> {
    let retention = cleanup.retention?;
    let days = number(
        "agent-history-days",
        copy::CLEANUP_DAYS,
        retention.terminal_run_age_ms / HISTORY_DAY_MS,
        |up| CleanupAction::Days { up },
        on_action,
    );
    let runs = number(
        "agent-history-runs",
        copy::CLEANUP_RUNS,
        i64::from(retention.max_terminal_runs),
        |up| CleanupAction::Runs { up },
        on_action,
    );
    let history = settings_group(
        copy::CLEANUP_HISTORY_GROUP,
        Some(copy::CLEANUP_HISTORY_DESCRIPTION.into()),
        None,
        [days, runs],
    );
    let kept = settings_group(copy::KEPT_GROUP, None, None, kept_rows(cleanup, on_action));
    Some(settings_groups([history.into_any_element(), kept.into_any_element()]))
}
