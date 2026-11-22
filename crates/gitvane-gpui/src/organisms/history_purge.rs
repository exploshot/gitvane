use gpui::prelude::*;
use gpui::{Div, SharedString, Stateful, div};
use shared_types::history_purge::{PurgeManifest, PurgeReport};
use shared_types::repository_insights::HistorySizeReport;

use crate::atoms::{
    ActionHandler, ButtonKind, action_click, button, edited_text, muted_text, section_title,
    text_action, text_input, toggle,
};
use crate::copy;
use crate::element_ids::{
    PURGE_ALL_REFS_ID, PURGE_APPLY_ID, PURGE_AUDIT_ID, PURGE_BACK_ID, PURGE_CLOSE_ID,
    PURGE_FINALIZE_CONFIRM_ID, PURGE_GITIGNORE_ID, PURGE_KEEP_EMPTY_ID, PURGE_LOAD_PREVIOUS_ID,
    PURGE_PANEL_SELECTOR, PURGE_PREVIEW_ID, PURGE_RUN_ID, PURGE_SLUG_CONFIRM, PURGE_SLUG_PATHS,
    PURGE_SLUG_REFS, PURGE_SLUG_RESULT, PURGE_SLUG_SECRETS, purge_blob_id, purge_field_id,
    purge_finalize_id, purge_previous_slug, purge_undo_id,
};
use crate::model::{
    HistoryPurgeModel, PurgeAction, PurgeField, PurgeStep, PurgeTarget, SizeAudit, short_oid,
};
use crate::molecules::{muted_row, option_row, panel_frame};
use crate::theme;

pub type PurgeHandler = ActionHandler<PurgeAction>;

pub fn purge_typed_text(
    model: &HistoryPurgeModel,
    keystroke: &gpui::Keystroke,
    cx: &gpui::App,
) -> Option<String> {
    let field = model.focused()?;
    edited_text(model.text(field), keystroke, field.multiline(), cx)
}

fn field_slug(field: PurgeField) -> &'static str {
    match field {
        PurgeField::Paths => PURGE_SLUG_PATHS,
        PurgeField::Refs => PURGE_SLUG_REFS,
        PurgeField::Secrets => PURGE_SLUG_SECRETS,
        PurgeField::Confirm => PURGE_SLUG_CONFIRM,
    }
}

fn target_slug(target: PurgeTarget) -> String {
    match target {
        PurgeTarget::Result => PURGE_SLUG_RESULT.to_owned(),
        PurgeTarget::Previous(index) => purge_previous_slug(index),
    }
}

fn labelled_field(
    model: &HistoryPurgeModel,
    field: PurgeField,
    title: &'static str,
    placeholder: &'static str,
    help: &'static str,
    on_action: &PurgeHandler,
) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(section_title(title))
        .child(
            text_input(
                purge_field_id(field_slug(field)),
                model.text(field),
                placeholder,
                model.focused() == Some(field),
                theme::PURGE_FIELD_MIN_HEIGHT_PX,
            )
            .on_click(action_click(on_action, PurgeAction::Focus(field))),
        )
        .child(muted_text(help))
}

fn switch(
    id: &'static str,
    label: &'static str,
    on: bool,
    action: PurgeAction,
    on_action: &PurgeHandler,
) -> Div {
    option_row(label, toggle(id, on, true, action_click(on_action, action)))
}

fn size_audit(model: &HistoryPurgeModel, on_action: &PurgeHandler) -> Div {
    let busy = matches!(model.size(), SizeAudit::Loading);
    let body = match model.size() {
        SizeAudit::Idle | SizeAudit::Loading => div(),
        SizeAudit::Unavailable => muted_row(copy::HISTORY_PURGE_SIZE_AUDIT_UNAVAILABLE),
        SizeAudit::Ready(report) => size_report(model, report, on_action),
    };
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(button(
            ButtonKind::Secondary,
            PURGE_AUDIT_ID,
            copy::HISTORY_PURGE_SIZE_AUDIT,
            !busy,
            action_click(on_action, PurgeAction::AuditSize),
        ))
        .child(body)
}

fn size_report(
    model: &HistoryPurgeModel,
    report: &HistorySizeReport,
    on_action: &PurgeHandler,
) -> Div {
    if report.blobs.is_empty() {
        return muted_row(copy::HISTORY_PURGE_SIZE_AUDIT_EMPTY);
    }
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(section_title(copy::HISTORY_PURGE_SIZE_AUDIT_TITLE))
        .child(muted_text(copy::history_purge_size_estimate(report.estimated_reclaimable_bytes)))
        .children(report.blobs.iter().enumerate().map(|(index, blob)| {
            let location = if blob.at_head {
                copy::HISTORY_PURGE_AT_HEAD
            } else if blob.retained_at_head {
                copy::HISTORY_PURGE_RETAINED_AT_HEAD
            } else {
                copy::HISTORY_PURGE_HISTORY_ONLY
            };
            option_row(
                SharedString::from(format!(
                    "{} {}",
                    blob.path,
                    copy::history_purge_size_row(
                        blob.size_bytes,
                        location,
                        &short_oid(&blob.first_commit),
                        &short_oid(&blob.last_commit),
                    )
                )),
                toggle(
                    purge_blob_id(index),
                    model.blob_selected(index),
                    true,
                    action_click(on_action, PurgeAction::ToggleBlob(index)),
                ),
            )
        }))
        .child(button(
            ButtonKind::Secondary,
            PURGE_APPLY_ID,
            copy::HISTORY_PURGE_SIZE_APPLY,
            model.selected_blob_count() > 0,
            action_click(on_action, PurgeAction::ApplyBlobs),
        ))
}

fn select_step(model: &HistoryPurgeModel, on_action: &PurgeHandler) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(muted_text(copy::HISTORY_PURGE_ROTATION))
        .child(labelled_field(
            model,
            PurgeField::Paths,
            copy::HISTORY_PURGE_PATHS,
            copy::HISTORY_PURGE_PATHS_PLACEHOLDER,
            copy::HISTORY_PURGE_PATH_HELP,
            on_action,
        ))
        .child(size_audit(model, on_action))
        .child(section_title(copy::HISTORY_PURGE_REFS))
        .child(switch(
            PURGE_ALL_REFS_ID,
            copy::HISTORY_PURGE_ALL_REFS,
            model.all_refs(),
            PurgeAction::ToggleAllRefs,
            on_action,
        ))
        .children((!model.all_refs()).then(|| {
            labelled_field(
                model,
                PurgeField::Refs,
                copy::HISTORY_PURGE_SELECTED_REFS,
                copy::HISTORY_PURGE_REFS_PLACEHOLDER,
                copy::HISTORY_PURGE_REF_HELP,
                on_action,
            )
        }))
        .child(labelled_field(
            model,
            PurgeField::Secrets,
            copy::HISTORY_PURGE_SECRETS,
            copy::HISTORY_PURGE_SECRETS_PLACEHOLDER,
            copy::HISTORY_PURGE_SECRET_HELP,
            on_action,
        ))
        .child(switch(
            PURGE_KEEP_EMPTY_ID,
            copy::HISTORY_PURGE_KEEP_EMPTY,
            model.keep_empty(),
            PurgeAction::ToggleKeepEmpty,
            on_action,
        ))
        .child(switch(
            PURGE_GITIGNORE_ID,
            copy::HISTORY_PURGE_ADD_GITIGNORE,
            model.add_gitignore(),
            PurgeAction::ToggleGitignore,
            on_action,
        ))
        .child(button(
            ButtonKind::Secondary,
            PURGE_PREVIEW_ID,
            copy::HISTORY_PURGE_PREVIEW,
            !model.busy(),
            action_click(on_action, PurgeAction::Preview),
        ))
}

fn report_rows(report: &PurgeReport) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(option_row(copy::HISTORY_PURGE_SCANNED, report.commits_scanned.to_string()))
        .child(option_row(copy::HISTORY_PURGE_REWRITTEN, report.commits_rewritten.to_string()))
        .child(option_row(copy::HISTORY_PURGE_DROPPED, report.commits_dropped.to_string()))
        .child(option_row(copy::HISTORY_PURGE_REMOVED, report.blobs_removed.to_string()))
        .child(option_row(copy::HISTORY_PURGE_REDACTED, report.blobs_redacted.to_string()))
        .child(option_row(copy::HISTORY_PURGE_SIGNATURES, report.signatures_dropped.to_string()))
        .child(section_title(copy::HISTORY_PURGE_MATCHED_PATHS))
        .children(report.removed_paths.iter().map(|path| muted_row(path.clone())))
        .children(
            report
                .removed_path_count
                .checked_sub(report.removed_paths.len())
                .filter(|remaining| *remaining > 0)
                .map(|remaining| muted_row(copy::history_purge_paths_remainder(remaining))),
        )
        .child(section_title(copy::HISTORY_PURGE_AFFECTED_REFS))
        .children(report.refs_updated.iter().map(|change| {
            muted_row(copy::history_purge_ref_change(
                &change.ref_name,
                &short_oid(&change.old_oid),
                &short_oid(&change.new_oid),
            ))
        }))
        .child(section_title(copy::HISTORY_PURGE_REMOTES))
        .children(remote_rows(report))
}

fn remote_rows(report: &PurgeReport) -> Vec<Div> {
    if report.remotes_containing.is_empty() {
        return vec![muted_row(copy::HISTORY_PURGE_NO_REMOTES)];
    }
    let mut rows: Vec<Div> = report
        .remotes_containing
        .iter()
        .map(|remote| {
            muted_row(copy::history_purge_remote(
                &remote.remote,
                &remote.branch,
                &short_oid(&remote.old_remote_oid),
            ))
        })
        .collect();
    rows.push(muted_row(copy::HISTORY_PURGE_FORCE_PUSH_GUIDANCE));
    rows
}

fn preview_step(
    model: &HistoryPurgeModel,
    report: &PurgeReport,
    name: &str,
    can_run: bool,
    on_action: &PurgeHandler,
) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(report_rows(report))
        .child(muted_text(copy::HISTORY_PURGE_BACKUP))
        .child(muted_text(copy::HISTORY_PURGE_LFS))
        .child(section_title(copy::HISTORY_PURGE_CONFIRM_LABEL))
        .child(muted_text(copy::history_purge_confirm_hint(name)))
        .child(
            text_input(
                purge_field_id(PURGE_SLUG_CONFIRM),
                model.text(PurgeField::Confirm),
                copy::HISTORY_PURGE_CONFIRM_PLACEHOLDER,
                model.focused() == Some(PurgeField::Confirm),
                theme::SETTINGS_TEXT_MIN_HEIGHT_PX,
            )
            .on_click(action_click(on_action, PurgeAction::Focus(PurgeField::Confirm))),
        )
        .children(model.busy().then(|| muted_text(copy::HISTORY_PURGE_RUNNING)))
        .child(
            div()
                .flex()
                .gap_2()
                .child(button(
                    ButtonKind::Secondary,
                    PURGE_BACK_ID,
                    copy::HISTORY_PURGE_BACK,
                    !model.busy(),
                    action_click(on_action, PurgeAction::Back),
                ))
                .child(button(
                    ButtonKind::Secondary,
                    PURGE_RUN_ID,
                    copy::HISTORY_PURGE_RUN,
                    can_run,
                    action_click(on_action, PurgeAction::Run),
                )),
        )
}

fn housekeeping_buttons(
    model: &HistoryPurgeModel,
    target: PurgeTarget,
    on_action: &PurgeHandler,
) -> Div {
    let slug = target_slug(target);
    div()
        .flex()
        .gap_2()
        .child(button(
            ButtonKind::Secondary,
            purge_undo_id(&slug),
            copy::HISTORY_PURGE_UNDO,
            !model.busy(),
            action_click(on_action, PurgeAction::Undo(target)),
        ))
        .child(button(
            ButtonKind::Secondary,
            purge_finalize_id(&slug),
            copy::HISTORY_PURGE_FINALIZE,
            !model.busy() && model.finalize_confirmed(),
            action_click(on_action, PurgeAction::Finalize(target)),
        ))
}

fn result_step(model: &HistoryPurgeModel, report: &PurgeReport, on_action: &PurgeHandler) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(muted_text(copy::HISTORY_PURGE_DONE))
        .child(option_row(copy::HISTORY_PURGE_RESULT_ID, report.purge_id.clone()))
        .child(report_rows(report))
        .children(report.refs_updated.iter().map(|change| muted_row(change.backup_ref.clone())))
        .child(muted_text(copy::HISTORY_PURGE_BACKUP))
        .child(muted_text(copy::HISTORY_PURGE_LFS))
        .child(finalize_confirmation(model, on_action))
        .child(housekeeping_buttons(model, PurgeTarget::Result, on_action))
}

fn finalize_confirmation(model: &HistoryPurgeModel, on_action: &PurgeHandler) -> Div {
    div().flex().flex_col().gap_1().child(muted_text(copy::HISTORY_PURGE_FINALIZE_WARNING)).child(
        switch(
            PURGE_FINALIZE_CONFIRM_ID,
            copy::HISTORY_PURGE_FINALIZE_CONFIRM,
            model.finalize_confirmed(),
            PurgeAction::ToggleFinalizeConfirmed,
            on_action,
        ),
    )
}

fn previous_row(
    model: &HistoryPurgeModel,
    index: usize,
    manifest: &PurgeManifest,
    on_action: &PurgeHandler,
) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .child(muted_text(copy::history_purge_previous_row(
            &manifest.purge_id,
            manifest.refs.len(),
            manifest.timestamp_unix_seconds,
        )))
        .child(housekeeping_buttons(model, PurgeTarget::Previous(index), on_action))
}

fn previous_section(model: &HistoryPurgeModel, on_action: &PurgeHandler) -> Div {
    let body = match model.previous() {
        None => div().child(button(
            ButtonKind::Secondary,
            PURGE_LOAD_PREVIOUS_ID,
            copy::HISTORY_PURGE_LOAD_PREVIOUS,
            !model.busy(),
            action_click(on_action, PurgeAction::LoadPrevious),
        )),
        Some([]) => muted_row(copy::HISTORY_PURGE_PREVIOUS_EMPTY),
        Some(manifests) => {
            div().flex().flex_col().gap_1().child(finalize_confirmation(model, on_action)).children(
                manifests
                    .iter()
                    .enumerate()
                    .map(|(index, manifest)| previous_row(model, index, manifest, on_action)),
            )
        }
    };
    div().flex().flex_col().gap_1().child(section_title(copy::HISTORY_PURGE_PREVIOUS)).child(body)
}

pub fn history_purge_panel(
    model: &HistoryPurgeModel,
    name: &str,
    can_run: bool,
    on_action: &PurgeHandler,
) -> Stateful<Div> {
    let body = match (model.step(), model.preview(), model.result()) {
        (PurgeStep::Preview, Some(report), _) => {
            preview_step(model, report, name, can_run, on_action)
        }
        (PurgeStep::Result, _, Some(report)) => result_step(model, report, on_action),
        _ => select_step(model, on_action),
    };
    panel_frame(PURGE_PANEL_SELECTOR)
        .id(PURGE_PANEL_SELECTOR)
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(section_title(copy::HISTORY_PURGE_TITLE))
                .child(text_action(
                    PURGE_CLOSE_ID,
                    copy::HISTORY_PURGE_CLOSE,
                    true,
                    action_click(on_action, PurgeAction::Close),
                )),
        )
        .child(body)
        .child(previous_section(model, on_action))
}
