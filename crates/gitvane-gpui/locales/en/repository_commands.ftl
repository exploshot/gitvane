command-fetch = Fetch
command-pull = Pull
command-push = Push
job-fetching = Fetching
job-automatic-fetching = Fetching automatically
job-pulling = Pulling
job-pushing = Pushing
job-loading-command-options = Loading repository command options
job-saving-command-options = Saving repository command options
fetch-failed = Fetch failed
pull-failed = Pull failed
push-failed = Push failed
push-hook-rejected = Push refused by the pre-push hook
command-options-load-failed = Could not load the repository command options
command-options-save-failed = Could not save the repository command options
command-outcome-invalid = The command returned invalid data
credential-warning = Git credential helper warning
command-busy = Another repository command is still running
command-options-unavailable = Repository command options are not loaded yet
command-no-branch-pull = Check out a local branch before pulling
command-no-branch-push = Check out a local branch before pushing
command-no-remote = No remote is configured; choose one in the options
command-remote-label = Remote
command-prune-label = Prune deleted remote references
command-tags-label = Download tags
command-no-verify-label = Skip the pre-push hook
command-last-pull = Last pull
command-policy-label = Integration policy
policy-fast-forward-only = Fast-forward only
policy-merge = Merge upstream changes
policy-rebase = Rebase local commits
fetch-hint = Download new commits and references without changing your branches.
policy-fast-forward-only-hint = Refuse to pull unless the branch can fast-forward.
policy-merge-hint = Merge the upstream into your branch, creating a merge commit.
pull-hint = Fetch and integrate the current branch's configured upstream.
push-hint = Push the current branch to the remote branch shown above.
push-asks-name = The upstream has another name than this branch. Choose where to push.
pull-up-to-date = Already up to date
pull-paused = Pull paused for conflict resolution
pull-cancelled = Pull cancelled
fetch-cancelled = Fetch cancelled
push-cancelled = Push cancelled
pull-left-local-changes = Pulled, with your uncommitted changes set aside
pull-cancel-failed = Could not cancel the pull
fetch-cancel-failed = Could not cancel the fetch
push-cancel-failed = Could not cancel the push
command-cancel-pull = Cancel pull
pull-rebase-hint = Replay local commits on the upstream. A conflict restores the branch.
pull-detached = Check out a local branch before pulling.
push-detached = Check out a local branch before pushing.
refusal-missing-upstream = the branch has no upstream
refusal-upstream-gone = the upstream branch is not on the remote
push-target-changed = The push target changed. Check it and push again.
refusal-detached-head = HEAD is detached
refusal-dirty-worktree = the working tree has uncommitted changes
refusal-operation-in-progress = another operation is in progress
refusal-diverged = local and upstream history diverged
refusal-head-changed = HEAD changed during the pull
refusal-unrelated-histories = histories are unrelated
push-tracking-ref-stale = Push succeeded, but the local remote-tracking ref is stale. Fetch to refresh it.
reason-host-key = the host key is not trusted
reason-unreachable = the host could not be reached
reason-ssh-key = the SSH key was not accepted
reason-sign-in = sign-in was refused
toolbar-commit = Commit
branch-menu = Branch actions
network-menu = Remote repository actions
menu-new-branch = New branch…
menu-rebase-interactive = Rebase interactively…
menu-compare-with-current = Compare with current commit
compare-needs-revisions = Enter both revisions to compare
compare-revision-too-long = That revision is too long
compare-needs-commit = Select a commit to compare with the current HEAD
menu-delete-branch = Delete branch…
view-history = History
view-menu = More repository views
view-prs = PRs
switch-repository = Switch repository
switcher-checkout = Check out branch
branch-switcher-hint = Local branches · branches in use open their worktree.
remotes-switcher-tooltip = Remotes
branch-detached = detached
branches-label = Branches
no-remotes = No remotes
no-branches = No branches
rejected-push-title = Push needs your attention
rejected-push-loading = Comparing the remote branch…
rejected-push-unknown = The remote branch could not be compared.
rejected-push-own = The remote commits are only older versions of your own commits. No commits would be lost.
rejected-push-pull = Pull and push again
rejected-push-overwrite = Overwrite the remote branch
rejected-push-pull-own = This brings the older versions of your commits back.
rejected-push-default-branch-unknown = GitVane could not tell whether this is the default branch, so overwrite is unavailable.
rejected-push-expand-first = More commits would be lost than are listed below. Expand the list first.
rejected-push-no-provider = no provider is available
rejected-push-not-linked = this repository is not linked to a signed-in provider
rejected-push-unverified = the link to the provider could not be verified; check the sign-in
rejected-push-no-target = Pull is unavailable: the remote branch and commit could not be determined.
rejected-push-unsupported = This provider does not support branch protection checks
rejected-push-pull-with = Pull with
rejected-push-merge = Merge
rejected-push-rebase = Rebase
rejected-push-remote-changed = The remote branch changed again. Review the updated commits before retrying.
rejected-push-ff-only = Git is configured with pull.ff=only. Diverged branches cannot be pulled with this policy.
command-unshallow = Fetch full history
history-cut-row = Older commits are not here: this repository is shallow
history-cut-load-failed = Could not check where the history starts
push-refused = {$reason} Check the server's rules for this branch, or push to another branch and open a pull request.
pull-done = Pull finished: {$status}
pull-refusal = Pull refused: {$reason}
push-done = Pushed {$branch} to {$remote}
push-ignored-hook = The '{$path}' hook was ignored because it's not set as executable.
command-options-of = {$label} options
rejected-push-deleted = {$remote}/{$branch} does not exist any more.
rejected-push-protected = {$remote} protects {$branch}. Use a pull request instead.
rejected-push-policy = Git pull policy: {$policy}
outcome-unknown-history = { $operation }: no answer. It may still be running on the remote computer. Check the history before you do it again.
outcome-unknown-changed-files = { $operation }: no answer. It may still be running on the remote computer. Check the changed files before you do it again.
push-to-target = Push to { $target }
push-publish-as = Publish as { $target }
remotes-count = { $count ->
    [one] { $count } remote
   *[other] { $count } remotes
}
pull-upstream-line = Upstream reference: { $upstream }
pull-previous-line = Previous commit: { $oid }
pull-fetched-line = Fetched commit: { $oid }
git-stopped-silent = Git stopped with status { $status } and gave no reason. Try again.
sign-in-refused-line = { $host } refused the sign-in. Reconnect the account or check its access.
sign-in-refused-account = { $host } refused the sign-in as { $account }. Reconnect the account or check its access.
fetch-updates = { $count ->
    [one] { $count } reference update
   *[other] { $count } reference updates
}
fetch-done-line = Fetched { $remote }: { $updates }
rejected-push-yours = { $count ->
    [one] { $remote }/{ $branch } has { $commits } that you do not have.
   *[other] { $remote }/{ $branch } has { $commits } that you do not have.
}
rejected-push-lost = { $count ->
    [one] { $commits } will be lost on the remote, which cannot be undone here.
   *[other] { $commits } will be lost on the remote, which cannot be undone here.
}
rejected-push-loss-unknown = How much would be lost on { $remote }/{ $branch } is not known.
rejected-push-loss-at-least = { $count ->
    [one] At least { $commits } will be lost on { $remote }/{ $branch }.
   *[other] At least { $commits } will be lost on { $remote }/{ $branch }.
}
rejected-push-older = Older commits are not here: fetch the full history first.
commits-over-limit = more than { $limit } commits
commits-counted = { $count ->
    [one] { $count } commit
   *[other] { $count } commits
}
rejected-push-commit-lost = { $oid }  { $subject } · { $author } · would be lost
rejected-push-default = { $branch } is the default branch on { $remote }. Use a pull request instead.
rejected-push-unprotected-unknown = GitVane could not check whether this branch is protected: { $reason }
commits-more-over-limit = more than { $count } more commits
commits-more = { $count ->
    [one] { $count } more commit
   *[other] { $count } more commits
}
rejected-push-listed = Only the first { $limit } commits that would be lost are listed. Overwriting drops all of them.
push-locks-host = Could not check locks on { $host }: { $reason }
push-locks = Could not check locks: { $reason }
