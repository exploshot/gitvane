agent-changes-open = Open changes
agent-changes-none = No files changed.
agent-changes-not-committed = Not committed
agent-changes-commits-pending = Commits can be read when the turn ends.
agent-changes-partial = The list is cut, the totals are partial.
agent-changes-commits-cut = Not every commit is listed.
agent-changes-not-started = This run has no working copy with changes.
agent-changes-worktree-gone = The copy of the run no longer exists.
agent-changes-worktree-changed = The copy of the run was changed by something else.
agent-changes-start-unknown = Where the run started is not known.
agent-changes-not-read = The changes could not be read in time.
agent-changes-read-again = Read again
agent-changes-cannot-open = These changes cannot be opened.
agent-changes-started-from = Started from
agent-output-latest = Latest output
agent-output-none-yet = No output yet.
agent-changes-load-failed = Could not read the changed files of the run
agent-output-load-failed = Could not read the latest output of the run
agent-activity-commit = Committed {$short_id} {$subject}
agent-changes-totals = { $count ->
    [one] { $count } file, +{ $added } −{ $removed }
   *[other] { $count } files, +{ $added } −{ $removed }
}
agent-changes-more = { $count ->
    [one] { $count } more file not listed here
   *[other] { $count } more files not listed here
}
