detail-title = Commit details
detail-idle = Select a commit to see its details
detail-load-failed = Could not load the commit details
detail-commit-missing = Commit unavailable
detail-commit-missing-line = This commit is no longer in the loaded history. Select another commit.
detail-outside-window = Commit outside the loaded history
detail-outside-window-line = This commit is older than the loaded graph window. Load more history to open it.
detail-path-missing = A changed file has no path
detail-no-files = This commit has no changed files
detail-commit-label = commit
detail-parent-label = parent
detail-root-parent = root commit
detail-root-diff = First commit — all files are additions against an empty tree.
detail-selected-guidance = History indexing will reveal it if reachable. You can also select another commit.
hash-previous = Previous commit
hash-merged = Merged commit
hash-previous-hint = The previous commit on the receiving branch. The diff below compares against this commit.
hash-merged-hint = The tip of another history brought into this merge.
hash-merge-explanation = This merge combines histories. The diff below compares with Previous commit.
hash-reveal = Show commit in History
detail-file-not-in-diff = The selected file is not in the loaded diff
job-loading-detail = Loading commit details
detail-files-eyebrow = CHANGED FILES
detail-history = History
detail-blame = Blame
detail-view-tree = Tree
detail-view-list = List
detail-stats-failed = Could not load the line counts
inspection-failed = Could not load the file inspection
inspection-no-history = This file has no history
inspection-no-lines = This file has no lines
blame-line-number-overflow = A blame line number exceeds the supported range
blame-lines-out-of-order = The blame lines are not numbered in order
blame-this-commit = This commit
blame-before-history = Older than the history here
blame-show-commit = Show commit
blame-needs-target = Blame needs a selected file at a known commit
blame-before-change = Blame before this change
job-loading-file-history = Loading file history
job-loading-blame = Loading file blame
job-loading-stats = Loading line counts
stats-binary = bin
stats-pending-reason = Counting changed lines in the background
stats-unavailable-provider = The provider did not report line counts for this file
detail-committed = committed {$when}
detail-files = {$count ->
    [one] {$count} file changed
   *[other] {$count} files changed
}
stats-truncated = Line counts for {$shown} of {$total} files
detail-copy-full-hash = Copy full commit hash
blame-needs-repository = Blame needs this repository cloned locally
relative-seconds = { $count ->
    [one] 1 second ago
   *[other] { $count } seconds ago
}
relative-minutes = { $count ->
    [one] 1 minute ago
   *[other] { $count } minutes ago
}
relative-hours = { $count ->
    [one] 1 hour ago
   *[other] { $count } hours ago
}
relative-days = { $count ->
    [one] yesterday
   *[other] { $count } days ago
}
