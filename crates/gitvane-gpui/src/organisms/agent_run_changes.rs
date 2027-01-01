use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{Div, div, px};
use shared_types::agent_run_changes::{AgentRunChangeSet, AgentRunChanges};

use crate::atoms::{ActionHandler, ButtonKind, action_click, button, caps_title, meta_text, press};
use crate::copy;
use crate::element_ids::{
    AGENT_CHANGES_OPEN_ID, AGENT_CHANGES_READ_AGAIN_ID, agent_changed_file_id,
};
use crate::model::{AgentRunAction, changed_file_entry, changes_unavailable_label};
use crate::molecules::changed_file_row;
use crate::theme;

fn file_list(set: &AgentRunChangeSet, on_action: &ActionHandler<AgentRunAction>) -> Div {
    let notes = [
        (set.uncommitted == Some(true)).then_some(copy::AGENT_CHANGES_NOT_COMMITTED),
        set.uncommitted.is_none().then_some(copy::AGENT_CHANGES_COMMITS_PENDING),
        set.files_cut.then_some(copy::AGENT_CHANGES_PARTIAL),
        set.commits_cut.then_some(copy::AGENT_CHANGES_COMMITS_CUT),
    ];
    let totals = (set.total_files > 0)
        .then(|| copy::agent_changes_totals(set.total_files, set.added, set.removed));
    let empty = (set.total_files == 0).then(|| meta_text(copy::AGENT_CHANGES_NONE));
    let listed = set.files.len().min(theme::AGENT_CHANGES_LISTED_FILES);
    let hidden = set.total_files.saturating_sub(listed as u64);
    let more = (hidden > 0).then(|| meta_text(copy::agent_changes_more(hidden)));
    let rows = set.files.iter().take(listed).enumerate().map(|(index, file)| {
        let entry = changed_file_entry(file);
        let row = changed_file_row(
            agent_changed_file_id(index),
            entry.title.clone(),
            0,
            &entry,
            false,
            None,
            action_click(on_action, AgentRunAction::OpenChanges),
        );
        div().h(px(theme::sized(theme::ROW_H_PX))).child(row)
    });
    layout::column(layout::COMPACT)
        .children(totals.map(meta_text))
        .children(notes.into_iter().flatten().map(meta_text))
        .children(empty)
        .child(div().children(rows))
        .children(more)
}

pub fn agent_changed_files(
    changes: &AgentRunChanges,
    openable: bool,
    on_action: &ActionHandler<AgentRunAction>,
) -> Div {
    let open = openable.then(|| {
        div().child(button(
            ButtonKind::Secondary,
            AGENT_CHANGES_OPEN_ID,
            copy::AGENT_CHANGES_OPEN,
            press(action_click(on_action, AgentRunAction::OpenChanges)),
        ))
    });
    let body = match changes {
        AgentRunChanges::Available { changes } => file_list(changes, on_action),
        AgentRunChanges::NoLongerAvailable { reason } => {
            div().child(meta_text(changes_unavailable_label(*reason)))
        }
        AgentRunChanges::NotReadInTime => layout::column(layout::COMPACT)
            .child(meta_text(copy::AGENT_CHANGES_NOT_READ))
            .child(div().child(button(
                ButtonKind::Secondary,
                AGENT_CHANGES_READ_AGAIN_ID,
                copy::AGENT_CHANGES_READ_AGAIN,
                press(action_click(on_action, AgentRunAction::ReadChangesAgain)),
            ))),
    };
    layout::column(layout::NORMAL)
        .child(caps_title(copy::COMMON_CHANGED_FILES))
        .child(body)
        .children(open)
}
