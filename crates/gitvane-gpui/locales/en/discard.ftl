job-restoring-discard = Restoring discarded changes
job-deleting-discard = Deleting discard entry
restore-discard-failed = Could not restore the discarded changes
file-reverted-message = File reverted
discard-cleanup-warning = Old discards were not fully cleaned up
discard-hunk-message = Hunk discarded
discard-reset-hard-message = Changes discarded
discard-unknown-operation-message = Changes discarded (unrecognised operation)
discard-unsaved-paths = These paths were not saved and cannot be brought back
discard-save-required-title = Some changes cannot be saved
discard-save-required-warning = Continuing discards these paths without a way to bring them back. Saved changes can be brought back in a checkout at the same commit. Ignored files are not saved.
discard-without-backup = Discard without backup
abort-changes-title = Abort and discard your changes?
abort-changes-warning = These files hold changes made by hand. They are kept with the discarded changes for 14 days and can be restored there.
abort-changes-subject = Changed by hand
abort-changes-confirm = Abort and keep them
discard-prompt-stale = That checkout is no longer shown; nothing was discarded. Try again from here.
discards-open = Discarded changes
discards-modal-title = Discarded changes
discards-loading = Reading discarded changes
discards-load-failed = Could not read discarded changes
discards-empty = No discarded changes in the last 14 days
discards-close = Close
discards-column-files = Files
discards-column-size = Size
discards-column-time = Time
discards-no-paths = (no paths)
discards-delete-title = Delete this discard entry for good?
discards-delete-warning = This discard entry is deleted permanently and cannot be brought back.
discards-delete-failed = Could not delete the discard entry
discards-key-hint = Esc closes
discard-file-warning = Working-tree changes to this file are discarded. You can bring this back: discarded changes are kept for 14 days or 500 MB per repository, whichever comes first. Ignored files are not saved.
discard-files-warning = Working-tree changes to these files are discarded. You can bring this back: discarded changes are kept for 14 days or 500 MB per repository, whichever comes first. Ignored files are not saved.
discard-reset-warning = The current branch moves to this commit and uncommitted changes are discarded. You can bring this back: discarded changes are kept for 14 days or 500 MB per repository, whichever comes first. Ignored files are not saved.
discard-worktree-warning = Local changes are saved before the directory is removed and can be brought back in a checkout at the same commit. Ignored files are not saved.
discard-worktree-branch-warning = The worktree directory and its branch are deleted. Local changes are saved first and can be brought back in a checkout at the same commit. Ignored files are not saved.
discard-branch-warning = The branch and its worktree are removed. Undo restores the branch, not the worktree directory. Local changes are saved first and can be brought back in a checkout at the same commit. Ignored files are not saved.
action-restore = Restore
discard-files-done = { $count ->
    [one] Changes to { $count } file discarded
   *[other] Changes to { $count } files discarded
}
discard-lines-done = { $count ->
    [one] { $count } line discarded
   *[other] { $count } lines discarded
}
discard-evicted = { $count ->
    [one] { $count } older entry was deleted for good to make room.
   *[other] { $count } older entries were deleted for good to make room.
}
discard-not-saved-paths = Too many paths changed at once; nothing was saved for this change.
discard-not-saved-size = The change was too large to save; nothing was saved for this change.
discard-not-saved-failed = Saving this change failed; nothing was saved.
discards-delete = Delete for good
discard-operation-files = Files
discard-operation-reset = Hard reset
discard-row-first-more = { $first } + { $more } more
discards-budget = { $used } of { $max } used · kept { $days } days
discards-unreadable = { $count ->
    [one] { $count } entry could not be read and was skipped
   *[other] { $count } entries could not be read and were skipped
}
discard-restored = { $count ->
    [one] Restored { $count } file
   *[other] Restored { $count } files
}
discard-restored-conflicts = { $restored }, { $conflicts } left with a conflict
