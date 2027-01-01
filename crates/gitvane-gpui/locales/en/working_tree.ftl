working-title = Working tree
job-loading-working = Loading working tree
job-loading-worktree-status = Loading worktree status
worktree-state-mismatch = The worktree state read did not match the request
worktree-status-failed = Could not load a worktree status
job-loading-working-diff = Loading working tree diff
job-opening-working-file = Opening working file
working-diff-subject = working tree
group-staged = Staged
group-unstaged = Unstaged
group-untracked = Untracked
action-stage-lines = Stage selected lines
action-unstage-lines = Unstage selected lines
action-discard-lines = Discard selected lines
action-stage-all = Stage all
action-unstage-all = Unstage all
action-stage-filtered = Stage filtered
action-unstage-filtered = Unstage filtered
working-filter-placeholder = Filter files
job-ignoring = Ignoring file
ignore-failed = Could not ignore the file
composer-busy = Another change is still running
composer-amend-head-unknown = The commit to amend is unknown
composer-amend-head-changed = HEAD moved since amend was enabled; toggle amend again to target the current commit
job-staging = Staging changes
job-unstaging = Unstaging changes
job-discarding = Discarding changes
job-reverting-file = Reverting file
file-revert-failed = Could not revert the file
job-reverting-hunk = Reverting hunk
job-committing = Creating commit
stage-failed = Could not stage the changes
stage-embedded-repository = Staged an embedded git repository
unstage-failed = Could not unstage the changes
discard-failed = Could not discard the changes
hunk-revert-failed = Could not revert the hunk
commit-failed = Could not create the commit
hunk-not-actionable = This hunk cannot be staged or discarded
discard-title = Discard this hunk?
discard-lines-title = Discard selected lines?
discard-lines-warning = The selected lines are removed from the working tree. You can bring this back: discarded changes are kept for 14 days or 500 MB per repository, whichever comes first.
discard-warning = The changes in this hunk are removed from the working tree. You can bring this back: discarded changes are kept for 14 days or 500 MB per repository, whichever comes first.
composer-amend-warning = Amending rewrites the previous commit
composer-amend-retarget = Target current HEAD
composer-amend = Amend previous commit
composer-options = Commit options
composer-push-after = Push after committing
composer-skip-hooks = Skip Git hooks
composer-committing = Committing…
composer-empty-message = Enter a commit summary
composer-nothing-staged = Stage changes before committing
composer-identity-missing = Git has no name and email for your commits yet. Enter them here for this commit, or save them in Settings.
composer-author-incomplete = Enter the author name and email
composer-author-reset = Use configured author
identity-load-failed = Could not read the commit identity
job-loading-identity = Loading commit identity
job-loading-message-insights = Reading commit message conventions
message-insights-failed = Could not read the commit message conventions
message-insights-unavailable = Commit-message guidance is unavailable for this repository.
message-subject-too-long-generic = Subject exceeds this repository’s length guideline.
message-expected-conventional = This repository usually uses conventional commit subjects.
message-expected-ticket-prefix = This repository usually starts subjects with a ticket key.
message-expected-ticket-suffix = This repository usually ends subjects with a ticket key.
message-subject-too-long = Subject exceeds this repository’s {$limit}-character guideline.
composer-suggestion-line = Suggested prefix: {$prefix}
composer-unfinished-message = { $operation } in progress. Continue finishes it with the message shown here, or Git's own when there is none.
composer-unfinished-keeps = { $operation } in progress. Continue finishes it and keeps its own message.
composer-nothing-staged-label = Nothing staged
composer-tab-stash = Stash
composer-fold = Fold the commit section
composer-unfold = Unfold the commit section
composer-amend-toggle = Amend
composer-describe-toggle = Describe
composer-describe = Describe current commit (@)
composer-identity-absent = Name and email are missing
composer-identity-enter = Enter
composer-commit-push-files = { $count ->
    [one] Commit { $count } file and push
   *[other] Commit { $count } files and push
}
composer-commit-files = { $count ->
    [one] Commit { $count } file
   *[other] Commit { $count } files
}
discard-selected-lines = { $count ->
    [one] { $count } line selected
   *[other] { $count } lines selected
}
