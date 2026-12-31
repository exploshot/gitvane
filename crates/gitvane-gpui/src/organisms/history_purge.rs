use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{Div, ScrollHandle, SharedString, Stateful, div};
use shared_types::history_purge::{PurgeManifest, PurgeReport};
use shared_types::repository_insights::HistorySizeReport;
use texts::Caption;

use crate::atoms::{
    ActionHandler, ButtonKind, action_press, action_press_if, button, edit_action, muted_text,
    scrollbar_frame, section_title, text_action, text_input, toggle,
};
use crate::copy;
use crate::element_ids::{
    PURGE_ALL_REFS_ID, PURGE_APPLY_ID, PURGE_AUDIT_ID, PURGE_BACK_ID, PURGE_CLOSE_ID,
    PURGE_FINALIZE_CONFIRM_ID, PURGE_GITIGNORE_ID, PURGE_KEEP_EMPTY_ID, PURGE_LOAD_PREVIOUS_ID,
    PURGE_PANEL_SCROLL_ID, PURGE_PANEL_SELECTOR, PURGE_PREVIEW_ID, PURGE_RUN_ID,
    PURGE_SLUG_CONFIRM, PURGE_SLUG_PATHS, PURGE_SLUG_REFS, PURGE_SLUG_RESULT, PURGE_SLUG_SECRETS,
    purge_blob_id, purge_field_id, purge_finalize_id, purge_previous_slug, purge_undo_id,
};
use crate::model::{
    HistoryPurgeModel, PurgeAction, PurgeField, PurgeStep, PurgeTarget, SizeAudit, short_oid,
};
use crate::molecules::{muted_row, option_row, panel_frame};
use crate::theme;

pub type PurgeHandler = ActionHandler<PurgeAction>;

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
    title: impl Into<Caption>,
    placeholder: impl Into<Caption>,
    help: impl Into<Caption>,
    on_action: &PurgeHandler,
) -> Div {
    let title: Caption = title.into();
    let placeholder: Caption = placeholder.into();
    let help: Caption = help.into();
    layout::column(layout::COMPACT)
        .child(section_title(title))
        .child(
            text_input(
                purge_field_id(field_slug(field)),
                model.text(field),
                placeholder,
                edit_action(on_action, move |text| PurgeAction::Type(field, text)),
            )
            .multiline_when(field.multiline(), theme::PURGE_FIELD_MIN_HEIGHT_PX),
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
    option_row(label, toggle(id, on, action_press(on_action, action)))
}

fn size_audit(model: &HistoryPurgeModel, on_action: &PurgeHandler) -> Div {
    let busy = matches!(model.size(), SizeAudit::Loading);
    let body = match model.size() {
        SizeAudit::Idle | SizeAudit::Loading => div(),
        SizeAudit::Unavailable(reason) => muted_row(copy::history_purge_size_unavailable(*reason)),
        SizeAudit::Ready(report) => size_report(model, report, on_action),
    };
    layout::column(layout::COMPACT)
        .child(button(
            ButtonKind::Secondary,
            PURGE_AUDIT_ID,
            copy::HISTORY_PURGE_SIZE_AUDIT,
            action_press_if(!busy, on_action, PurgeAction::AuditSize),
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
    layout::column(layout::COMPACT)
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
                        location.as_str(),
                        &short_oid(&blob.first_commit),
                        &short_oid(&blob.last_commit),
                    )
                )),
                toggle(
                    purge_blob_id(index),
                    model.blob_selected(index),
                    action_press(on_action, PurgeAction::ToggleBlob(index)),
                ),
            )
        }))
        .child(button(
            ButtonKind::Secondary,
            PURGE_APPLY_ID,
            copy::HISTORY_PURGE_SIZE_APPLY,
            action_press_if(model.selected_blob_count() > 0, on_action, PurgeAction::ApplyBlobs),
        ))
}

fn select_step(model: &HistoryPurgeModel, on_action: &PurgeHandler) -> Div {
    layout::column(layout::NORMAL)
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
            copy::HISTORY_PURGE_ALL_REFS.as_str(),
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
            copy::HISTORY_PURGE_KEEP_EMPTY.as_str(),
            model.keep_empty(),
            PurgeAction::ToggleKeepEmpty,
            on_action,
        ))
        .child(switch(
            PURGE_GITIGNORE_ID,
            copy::HISTORY_PURGE_ADD_GITIGNORE.as_str(),
            model.add_gitignore(),
            PurgeAction::ToggleGitignore,
            on_action,
        ))
        .child(button(
            ButtonKind::Secondary,
            PURGE_PREVIEW_ID,
            copy::HISTORY_PURGE_PREVIEW,
            action_press_if(!model.busy(), on_action, PurgeAction::Preview),
        ))
}

fn report_rows(report: &PurgeReport) -> Div {
    layout::column(layout::COMPACT)
        .child(option_row(copy::HISTORY_PURGE_SCANNED, report.commits_scanned.to_string()))
        .child(option_row(copy::HISTORY_PURGE_REWRITTEN, report.commits_rewritten.to_string()))
        .child(option_row(copy::HISTORY_PURGE_DROPPED, report.commits_dropped.to_string()))
        .child(option_row(copy::HISTORY_PURGE_REMOVED, report.blobs_removed.to_string()))
        .child(option_row(copy::HISTORY_PURGE_REDACTED, report.blobs_redacted.to_string()))
        .child(option_row(copy::HISTORY_PURGE_SIGNATURES, report.signatures_dropped.to_string()))
        .children(copy::history_purge_paths(report).map(|(heading, paths)| {
            layout::column(layout::COMPACT)
                .child(section_title(heading))
                .children(paths.into_iter().map(muted_row))
        }))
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
    layout::column(layout::NORMAL)
        .child(report_rows(report))
        .child(muted_text(copy::HISTORY_PURGE_BACKUP))
        .child(muted_text(copy::HISTORY_PURGE_LFS))
        .child(section_title(copy::HISTORY_PURGE_CONFIRM_LABEL))
        .child(muted_text(copy::history_purge_confirm_hint(name)))
        .child(text_input(
            purge_field_id(PURGE_SLUG_CONFIRM),
            model.text(PurgeField::Confirm),
            copy::HISTORY_PURGE_CONFIRM_PLACEHOLDER.as_str(),
            edit_action(on_action, |text| PurgeAction::Type(PurgeField::Confirm, text)),
        ))
        .children(model.busy().then(|| muted_text(copy::HISTORY_PURGE_RUNNING)))
        .child(
            layout::row(layout::NORMAL)
                .child(button(
                    ButtonKind::Secondary,
                    PURGE_BACK_ID,
                    copy::HISTORY_PURGE_BACK,
                    action_press_if(!model.busy(), on_action, PurgeAction::Back),
                ))
                .child(button(
                    ButtonKind::Secondary,
                    PURGE_RUN_ID,
                    copy::HISTORY_PURGE_RUN,
                    action_press_if(can_run, on_action, PurgeAction::Run),
                )),
        )
}

fn housekeeping_buttons(
    model: &HistoryPurgeModel,
    target: PurgeTarget,
    on_action: &PurgeHandler,
) -> Div {
    let slug = target_slug(target);
    layout::row(layout::NORMAL)
        .child(button(
            ButtonKind::Secondary,
            purge_undo_id(&slug),
            copy::HISTORY_PURGE_UNDO.as_str(),
            action_press_if(!model.busy(), on_action, PurgeAction::Undo(target)),
        ))
        .child(button(
            ButtonKind::Secondary,
            purge_finalize_id(&slug),
            copy::HISTORY_PURGE_FINALIZE.as_str(),
            action_press_if(
                !model.busy() && model.finalize_confirmed(),
                on_action,
                PurgeAction::Finalize(target),
            ),
        ))
}

fn result_step(model: &HistoryPurgeModel, report: &PurgeReport, on_action: &PurgeHandler) -> Div {
    layout::column(layout::NORMAL)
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
    layout::column(layout::COMPACT).child(muted_text(copy::HISTORY_PURGE_FINALIZE_WARNING)).child(
        switch(
            PURGE_FINALIZE_CONFIRM_ID,
            copy::HISTORY_PURGE_FINALIZE_CONFIRM.as_str(),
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
    gpui_base::h_flex()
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
            action_press_if(!model.busy(), on_action, PurgeAction::LoadPrevious),
        )),
        Some([]) => muted_row(copy::HISTORY_PURGE_PREVIOUS_EMPTY),
        Some(manifests) => {
            layout::column(layout::COMPACT).child(finalize_confirmation(model, on_action)).children(
                manifests
                    .iter()
                    .enumerate()
                    .map(|(index, manifest)| previous_row(model, index, manifest, on_action)),
            )
        }
    };
    layout::column(layout::COMPACT).child(section_title(copy::HISTORY_PURGE_PREVIOUS)).child(body)
}

pub fn history_purge_panel(
    model: &HistoryPurgeModel,
    name: &str,
    can_run: bool,
    scroll: &ScrollHandle,
    on_action: &PurgeHandler,
) -> Stateful<Div> {
    let body = match (model.step(), model.preview(), model.result()) {
        (PurgeStep::Preview, Some(report), _) => {
            preview_step(model, report, name, can_run, on_action)
        }
        (PurgeStep::Result, _, Some(report)) => result_step(model, report, on_action),
        _ => select_step(model, on_action),
    };
    let content = panel_frame(PURGE_PANEL_SELECTOR)
        .id(PURGE_PANEL_SELECTOR)
        .child(
            gpui_base::h_flex()
                .justify_between()
                .child(section_title(copy::HISTORY_PURGE_TITLE))
                .child(text_action(
                    PURGE_CLOSE_ID,
                    copy::HISTORY_PURGE_CLOSE,
                    action_press(on_action, PurgeAction::Close),
                )),
        )
        .child(body)
        .child(previous_section(model, on_action));
    scrollbar_frame(PURGE_PANEL_SCROLL_ID, scroll, content)
}
