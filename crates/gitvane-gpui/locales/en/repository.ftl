history-scope-detached = History list is unavailable
sidebar-collapse = Collapse Explorer
sidebar-expand = Expand Explorer
sidebar-new-branch = New branch
sidebar-more-actions = More repository actions
sidebar-reveal-head = Scroll the graph to HEAD
section-action-worktrees = Manage worktrees
section-action-submodules = Refresh submodules
action-stash-changes = Stash changes
action-add-subtree = Add subtree
sidebar-head-clean = Clean
open-summary-save-failed = Could not save the repository summary
branch-no-upstream = No upstream configured
section-remote-host = Remote host
host-specs-unknown = Host specs not requested yet
host-specs-unavailable = Host specs unavailable
host-specs-load-failed = Could not read the remote host specs
host-unavailable = Remote host unavailable
host-summary-failed = Could not read the remote host details
job-loading-host-specs = Loading remote host specs
section-branches = Local
section-remotes = Remotes
section-tags = Tags
tags-load-failed = Could not read the repository tags
tags-not-all-shown = Not all tags are shown: showing the newest
worktrees-unavailable = Worktrees unavailable
worktrees-load-failed = Could not read the repository worktrees
submodules-load-failed = Could not read the repository submodules
subtrees-load-failed = Could not read the repository subtrees
section-stashes = Stashes
section-worktrees = Worktrees
section-submodules = Submodules
section-subtrees = Subtrees
section-pull-requests = Pull requests
sidebar-filter-placeholder = Filter or contains:SHA
branch-contains-failed = Could not list the branches containing the commit
job-branch-contains = Finding branches containing the commit
sidebar-empty = No matching entries
sidebar-empty-detail = Clear the filter to see every branch, tag, stash, worktree, submodule and subtree.
operation-merge = Merge in progress
operation-rebase = Rebase in progress
operation-cherry-pick = Cherry-pick in progress
operation-revert = Revert in progress
repository-locate = Locate repository
job-loading-repository = Loading repository
job-indexing-code = Indexing code for search
code-index-failed = The code index could not be updated
code-index-full = The code index reached its size limit
job-loading-listings = Loading tags, worktrees and submodules
listings-load-failed = Could not load tags, worktrees and submodules
job-loading-subtrees = Loading subtrees
job-counting-divergence = Counting branch divergence
divergence-load-failed = Could not count branch divergence
job-loading-remotes = Loading remotes
remotes-load-failed = Could not load the remotes
repository-load-failed = Could not load the repository
repository-watch-failed = Repository changes are no longer tracked
repository-unavailable = Repository unavailable
job-loading-history = Loading commit history
job-checking-selection = Checking the selected commits
history-load-failed = Could not load the commit history
stash-part-tracked = Tracked files
stash-part-untracked = Untracked files
stash-copy-patch = Copy patch
stash-ask-drop = Drop…
stash-confirm-drop = Drop stash
stash-base-label = Based on
stash-show-base = Show base in history
history-actions = History actions
compare-action = Compare
compare-form-action = Compare revisions…
compare-load = Load
compare-close = Close comparison form
compare-pick-ref = References
compare-old-ref-title = Old reference
compare-new-ref-title = New reference
compare-old-placeholder = Old SHA or ref
compare-new-placeholder = New SHA or ref
compare-path-placeholder = Limit to path (optional)
history-find-placeholder = Find commits by message, author or SHA
code-search-placeholder = Search added or removed code, or list a range A..B
commit-filter-scope = Filter
filter-search-placeholder = author: since: until: path:
filter-all-branches = All branches
filter-needs-prefix = Start with author:, since:, until: or path:
find-previous = Previous match
find-next = Next match
find-close = Clear find
history-empty = No commits yet
history-search-loaded-only = Searches the loaded history. Commits outside this history are not included.
worktree-path-unavailable = The worktree is no longer listed
submodule-path-unavailable = The submodule is no longer listed
ref-target-unavailable = The ref has no commit to show in history
commit-unreachable = The commit is not reachable from any ref
job-revealing-commit = Locating commit in history
commit-date-format = %Y-%m-%d %H:%M
compare-old-is-ancestor = first is an ancestor of second
compare-since-split = Changes since they split
compare-direct = Difference between the two
compare-unrelated = No shared history: difference between the two
compare-ancestry-failed = Could not determine whether the first revision is an ancestor
commit-search-scope = Commits
code-search-scope = Code changes
code-search-empty = No matching commits
code-search-found = Matching commits
code-search-truncated = Search stopped at its commit or result bound
code-search-unsearched = Not every commit was searched
code-search-truncated-unsearched = Search stopped at its commit or result bound; not every commit was searched
code-search-too-long = Search text is too long
code-search-failed = Code history search is unavailable
job-code-search = Searching code history
code-search-files-scope = Current files (last commit)
code-search-files-placeholder = Search the code of the last commit
code-search-no-lines = No matches in the last commit
code-search-incomplete = The code index is not complete yet; showing what is found so far
code-search-files-truncated = Showing the best matches only
code-search-files-failed = Code search is unavailable
job-file-search = Searching current files
graph-column-refs = Branch / tag
graph-column-graph = Graph
graph-column-message = Commit message
graph-column-author = Author
graph-column-when = When
graph-column-sha = SHA
graph-wip-label = WIP
graph-wip-current = Current workspace
graph-wip-modified = M
graph-ref-menu-current = Current
graph-ref-menu-read-only = No checkout from here
graph-ref-kind-local = Local branch
graph-ref-kind-remote = Remote branch
graph-ref-kind-tag = Tag
graph-ref-menu-switch = Switch branch
graph-ref-menu-open-worktree = Open worktree
graph-ref-menu-busy = Wait for the current repository operation to finish.
repository-refresh = Refresh
repository-settings = Settings
branch-tip-tracked-by = Tracked by
branch-tip-ahead = Ahead
branch-tip-behind = Behind
branch-card-untracked = Not tracking a remote branch
branch-card-tip = Tip commit
repository-search-placeholder = Search recent repositories…
branch-search-placeholder = Search local branches…
remotes-search-placeholder = Search remotes…
branch-switcher-switching = Switching branch…
job-graph-insights = Loading history insights
graph-insights-show = Show history insights
graph-insights-hide = Hide history insights
graph-insights-title = Commit dates
job-graph-heat = Loading commit heat
graph-heat-load-failed = Commit heat could not be loaded
graph-heat-overlay = Commit heat
graph-heat-off = Off
graph-heat-churn = Churn
graph-heat-files-changed = Files changed
graph-insights-clear = Clear
graph-insights-none = No commits in this date range
graph-insights-range-invalid = The selected date range is not valid
trust-folder-title = Trust this folder?
trust-folder-warning = Git settings and hooks in a folder can run programs as you. Trust it only if you know who put it there. Adds it to safe.directory.
trust-folder-confirm = Trust this folder
trust-folder-failed = The folder could not be trusted
upstream-gone = {$upstream} (not on the remote)
host-daemon = Daemon {$version}
host-repositories = {$count ->
    [one] {$count} repository open
   *[other] {$count} repositories open
}
back-to-parent = Back to {$label}
stash-drop-question = Drop {$reference}?
relative-elapsed = {$amount}{$suffix} ago
agent-run-worktree = Agent run {$short_id}
graph-ref-worktree = Checked out in {$path}
head-ref = HEAD → {$name}
commit-count = {$count ->
    [one] {$count} commit
   *[other] {$count} commits
}
code-search-words-only = Only words were searched
code-consent-failed = Consent for code search by meaning was not saved
code-share-full = The team space has no room for more of the shared code index
sidebar-remote-actions = Remote actions
changed-file-count = { $count ->
    [one] { $count } changed file
   *[other] { $count } changed files
}
upstream-gone-note = upstream not on the remote
core-count = { $count ->
    [one] { $count } core
   *[other] { $count } cores
}
find-counter-of = { $position } of { $total }
find-counter-results = { $count ->
    [one] { $count } result
   *[other] { $count } results
}
search-field-clear = Clear
code-search-unsearched-line = Commits not searched, their contents are not cloned: { $commits }. Fetching reads the files of up to { $limit } commits
graph-wip-open-worktree = Open Worktree
graph-wip-conflicted-count = { $count ->
    [one] { $count } conflicted file
   *[other] { $count } conflicted files
}
graph-wip-modified-count = { $count ->
    [one] { $count } modified file
   *[other] { $count } modified files
}
graph-wip-added-count = { $count ->
    [one] { $count } added file
   *[other] { $count } added files
}
graph-wip-deleted-count = { $count ->
    [one] { $count } deleted file
   *[other] { $count } deleted files
}
worktree-row-unavailable = Unavailable
overlap-hidden-files = (+{ $count } more)
overlap-partner = Also uncommitted in { $partner }: { $files }
overlap-hidden-partners = +{ $count } more
also-checked-out = Also checked out in { $paths }
branch-up-to-date = { $local } is up to date with { $upstream }
branch-ahead-of = { $local } is { $ahead } ahead of { $upstream }
branch-behind-of = { $local } is { $behind } behind { $upstream }
branch-diverged-from = { $local } is { $ahead } ahead and { $behind } behind { $upstream }
trust-folder-owned = { $folder } belongs to { $owner }.
trust-folder-allows = { $folder } belongs to { $owner }. Trusting allows { $allowed }.
repository-path-unnamed = The repository path has no directory name
history-invalid-commit-date = history page carries an invalid commit timestamp
history-page-too-large = history page request exceeds the page size range
history-not-loaded = history has no loaded snapshot to page backwards from
