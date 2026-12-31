kept-group = Kept worktrees
kept-empty = No kept worktrees
kept-open = Open
kept-discard = Discard
kept-discard-title = Discard this worktree
kept-discard-warning = The worktree folder is removed. It is checked again, and stays if anything is only there.
kept-nothing = Nothing only here
kept-in-use = In use
kept-has-work = Has unsaved work
kept-unchecked = Not checked
job-loading-cleanup = Loading kept worktrees
job-discarding-kept = Discarding the worktree
cleanup-load-failed = Could not load the kept worktrees
kept-discard-failed = The worktree was not discarded
agent-kept-commits = { $count ->
    [one] { $count } commit
   *[other] { $count } commits
}
agent-kept-files = { $count ->
    [one] { $count } changed or new item
   *[other] { $count } changed or new items
}
agent-kept-ignored = { $count ->
    [one] { $count } ignored item
   *[other] { $count } ignored items
}
agent-kept-nested = a nested repository or submodule
agent-kept-operation = an unfinished operation
agent-kept-and = { $first } and { $second }
agent-kept-only-here = { $held } only here
