job-loading-review-drafts = Loading pending review comments
job-saving-review-draft = Saving pending review comment
job-recovering-review-draft = Updating pending review comments
job-deleting-review-draft = Deleting pending review comment
review-drafts-load-failed = Could not load the pending review comments
review-draft-save-failed = Could not save the pending review comment
review-draft-marks-failed = Could not mark the pending comment ranges
review-draft-delete-failed = Could not delete the pending review comment
review-side-tab-pending = Pending
review-pending-empty = No pending comments. Click a diff line to add one
review-pending-stale = Stale
review-pending-on-file = Goes on the file
review-pending-send-on-file = Send on the file
review-pending-not-on-file = Do not send on the file
review-draft-place-failed = Could not place the pending comments on the new commits
review-draft-edit-dropped = A pending comment was removed while you edited it
review-draft-kept = Saved as a draft comment. It is not sent until you submit your review.
review-unsent-title = Discard the unfinished text?
review-unsent-summary = Review summary
review-unsent-quick-review = Quick review text
review-unsent-pr-comment = Pull request comment
review-unsent-comment = Draft comment
review-unsent-warning = This text is not saved. It is lost if you close.
review-unsent-discard = Discard and close
review-unsent-keep = Keep editing
review-draft-commit-missing = A commit of this review is no longer available, most likely after a force-push. Reload the review and try again
review-drafts-changed-unsent = The review was not sent because its draft comments changed.
review-drafts-count-failed = The draft comments could not be counted
review-draft-insert-suggestion = Insert suggestion
review-draft-suggestion-unavailable = The selected lines are not fully visible in the diff
review-draft-save = Save comment
review-draft-saving = Saving…
review-draft-placeholder = Write the comment
review-draft-body-required = Write a comment before saving
review-draft-reconciled = Checked the submission with the provider
review-draft-recovery-failed = Could not update the pending review comments
review-draft-nothing-to-save = There is no pending comment to save
review-draft-comment-missing = The pending comment no longer exists
review-draft-busy = Wait for the pending comment update to finish
review-draft-composer-open = Save or close the pending comment before updating the pending comments
review-draft-not-ready = The pending comments are not loaded. Refresh the review and try again
review-pending-unconfirmed = A previous submission was not confirmed. Check it with the provider, or resolve it here
review-pending-interrupted = A previous submission was interrupted. Check it with the provider before discarding these comments
review-pending-head-moved = The pull request head moved. Discard these comments to review the new head
review-pending-reconcile = Check with provider
review-pending-confirm = Mark as submitted
review-pending-reopen = Reopen for editing
review-pending-discard = Discard pending comments
review-pending-discard-confirm = Confirm discard
review-unsent-commit-message = Commit message
review-unsent-issue-comment = Issue comment
review-unsent-agent-task = Agent task
review-unsent-flow-text = Flow text
review-unsent-pull-request-text = Pull request title and description
review-unsent-new-pull-request = New pull request
review-unsent-creating-pull-request = A pull request that is being created
review-unsent-message-rewrite = Commit message rewrite
review-unsent-patch = Pasted patch
conflict-choices-lost = Conflict choices were not kept
review-drafts-go-along = {$count ->
    [one] 1 draft comment goes along
   *[other] {$count} draft comments go along
}
review-draft-composer-title = Comment on {$location}
review-pending-edit = Edit
review-pending-delete = Remove
review-pending-edit-save = Save
review-pending-edit-placeholder = Edit the pending comment
review-draft-edit-gone = Your unsaved text
review-pending-comments = { $count ->
    [one] { $count } pending comment
   *[other] { $count } pending comments
}
review-names-and-more = { $names } and { $count } more
review-choices-lost = { $count ->
    [one] { $names } changed on disk. Open it in the conflict view and choose again.
   *[other] { $names } changed on disk. Open them in the conflict view and choose again.
}
