branch-review-title = Branch review
branch-review-close = Close
branch-review-branch = Branch
branch-review-path = File path
branch-review-path-placeholder = File path for a new thread
branch-review-line = Line
branch-review-line-placeholder = Line number for a new thread
branch-review-body = Comment
branch-review-body-placeholder = Comment text
branch-review-load = Show review
branch-review-open-thread = Open thread
branch-review-reply = Reply to selected thread
branch-review-verdicts = Verdicts
branch-review-threads = Threads
branch-review-no-threads = This branch has no review threads at this head.
branch-review-no-verdicts = No verdicts at this head.
branch-review-reanchored = { $count ->
    [one] { $count } thread re-anchored to this head
   *[other] { $count } threads re-anchored to this head
}
branch-review-outdated = { $count ->
    [one] { $count } thread outdated
   *[other] { $count } threads outdated
}
branch-review-stale = { $count ->
    [one] { $count } thread on unavailable heads hidden
   *[other] { $count } threads on unavailable heads hidden
}
branch-review-branch-required = Enter a branch name to review.
branch-review-body-required = Enter a comment first.
branch-review-thread-required = Select a thread to reply to.
branch-review-line-invalid = Enter a line number for the new thread.
branch-review-failed = Could not load the branch review
job-branch-review = Loading branch review
branch-review-head-line = {$branch} at {$head}
