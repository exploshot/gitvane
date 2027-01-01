bisect-history-menu-action = Find what broke…
bisect-commit-menu-action = This commit is bad, find where it broke
palette-action-bisect = Bisect: find the commit that broke something
bisect-preview-title = Find the commit that broke this
bisect-good-label = Good (worked)
bisect-bad-label = Bad (broken)
bisect-good-placeholder = A commit, branch or tag that still worked
bisect-bad-placeholder = A commit, branch or tag that is broken
bisect-swap = Swap
bisect-first-parent-only = Follow first parents only
bisect-paths-label = Limit to paths (optional)
bisect-paths-placeholder = One path per line
bisect-start = Start
bisect-cancel = Cancel
bisect-preview-loading = Checking the commit range…
bisect-preview-needs-pair = Choose a good and a bad commit to continue.
bisect-preview-merge-base-note = The good and bad commits share no direct ancestry; bisecting starts from their merge base.
bisect-preview-cleanup-note = Build output in this folder is deleted when you stop.
bisect-bar-testing = Bisecting
bisect-bar-needs-good = Mark the current commit good or bad to continue.
bisect-bar-needs-bad = Mark the current commit good or bad to continue.
bisect-bar-off-commit = The bisect worktree is not on the commit to test.
bisect-bar-leftover = This bisect finished testing but was not stopped.
bisect-bar-without-checkout = This bisect has no worktree to test in.
bisect-bar-unreadable = This bisect's state could not be read.
bisect-bar-fixed-since = The bad commit is now reachable from the good commit; choose the pair again.
bisect-good = Good
bisect-bad = Bad
bisect-skip = Skip
bisect-take-back = Take back the last answer
bisect-next = Go to the commit to test
bisect-open = Open
bisect-view-result = View result
bisect-stop = Stop
job-bisect-start = Starting the bisect
job-bisect-step = Recording the answer
job-bisect-stop = Stopping the bisect
job-bisect-run = Running the automatic bisect
bisect-result-title = First bad commit
bisect-result-ambiguous-title = Several commits could be first
bisect-result-ambiguous-line = Git could not narrow this to a single commit; choose one below to act on it.
bisect-result-pull-request-not-found = No pull request found for this commit
bisect-result-pull-request-not-connected = Connect an account to look up its pull request
bisect-result-pull-request-failed = Could not ask the provider
bisect-result-pull-request-unsupported = This provider does not support looking up a commit's pull request
bisect-result-tested-title = Tested commits
bisect-result-revert = Revert
bisect-result-open = Open
bisect-result-copy-report = Copy report
bisect-result-stop = Stop and clean up
bisect-result-close = Close
bisect-stop-confirm-title = Stop this bisect?
bisect-stop-confirm-warning = Stopping deletes this worktree folder, including ignored files such as build output.
bisect-stop-confirm-warning-other = This bisect was started elsewhere; stopping it only ends the test, its worktree is kept.
bisect-stop-confirm = Stop
bisect-stop-dirty-title = This worktree has unsaved changes
bisect-stop-dirty-warning = Stopping deletes the worktree. A copy of these files is kept under Discarded changes, ignored files such as build output are not kept.
bisect-stop-dirty-confirm = Stop anyway
bisect-stopped = Bisect stopped
bisect-stopped-worktree-removed = Bisect stopped and its worktree removed
bisect-start-failed = Could not start the bisect
bisect-step-failed = Could not record that answer
bisect-stop-failed = Could not stop the bisect
bisect-preview-failed = Could not check the commit range
bisect-mark-possible = Still to test
bisect-possible-failed = The commits still to test could not be marked.
bisect-mark-current = Currently being tested
bisect-mark-good = Marked good
bisect-mark-bad = Marked bad
bisect-mark-skipped = Skipped
worktree-remove-bisect = This worktree is running a bisect; stop it first
bisect-automatic = Automatic…
bisect-run-title = Run a command for each tested commit
bisect-run-command-label = Command
bisect-run-command-placeholder = Typed each time; never saved
bisect-run-location-host = On this computer, with your rights
bisect-run-resolving = Checking where this can run…
bisect-run-not-allowed-title = Not allowed
bisect-run-not-allowed-remote = Automatic runs only work on a repository open on this computer.
bisect-run-confirm = Confirm
bisect-run-run = Run
bisect-run-stop = Stop
bisect-run-stopping = Stopping…
bisect-run-stopped = Stopped
bisect-run-interrupted = The automatic bisect run was interrupted when GitVane closed. The bisect stays where it is; run the command again to continue.
bisect-run-back = Back
bisect-run-access-scope = This is saved for the repository and also applies to agent runs.
bisect-run-gone = This bisect is no longer available.
bisect-run-paused-title = Confirm this commit
bisect-run-cancelled = Automatic run cancelled. The answers recorded so far are kept.
bisect-run-start-failed = Could not run the automatic bisect
bisect-run-access-failed = Could not check where this can run
bisect-run-guest-unavailable = the repository's run method is unavailable
bisect-run-view-closed = the repository view was closed during the run
bisect-preview-first-commit = First commit to test: {$short_oid}
bisect-preview-worktree = Runs in a separate worktree: {$path}
bisect-stop-dirty-subject = {$modified} modified and {$untracked} untracked paths
bisect-run-testing-line = Testing {$short_oid}
bisect-run-stopped-line = Stopped: {$reason}. No further commits were marked.
bisect-preview-commits = { $count ->
    [one] { $count } commit to test
   *[other] { $count } commits to test
}
bisect-preview-steps = { $count ->
    [one] About { $count } step
   *[other] About { $count } steps
}
bisect-last-step = Last step
bisect-steps-left = { $count ->
    [one] About { $count } step left
   *[other] About { $count } steps left
}
bisect-bar-more-running = { $count ->
    [one] { $count } more bisect is running
   *[other] { $count } more bisects are running
}
bisect-revert-to-branch = Revert { $oid }? The new commit goes to { $branch }.
bisect-revert-to-head = Revert { $oid }? The new commit goes to the detached HEAD.
bisect-run-timeout = Time limit per run, in seconds (1 to { $maximum })
bisect-run-tested-line = Tested: { $commit }
bisect-run-steps-left-line = Steps left: { $steps }
bisect-report-first-bad = First bad commit: { $commit }
bisect-report-tested = Tested commits:
