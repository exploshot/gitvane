stack-toggle = Stacks
stack-refresh = Refresh
stack-empty-title = No stacks yet
stack-empty-reason = No native stacks or stacked branches were detected in this repository.
stack-empty-heading = Give related branches a path forward.
stack-empty-explainer = A stack connects branches in order from the trunk: review each branch, restack when a parent moves, and submit pull requests from one place.
stack-empty-candidates-reason = Stack candidates are ready. You can also create or import a stack.
stack-empty-importable-reason = An importable stack was detected. Review its metadata or create a native stack.
stack-action-dismiss-import = Not now
stack-import-handoff-banner = Import keeps the recorded branch relationships. GitVane manages the stack after import; foreign tool metadata stays unchanged.
stack-rail-title = Stacks
stack-built-on = Built on
stack-candidates = Discovered stack candidates
stack-operations = Operations
stack-no-selection-title = No stack selected
stack-no-selection-detail = Select a stack to inspect its branches.
stack-recovery-review = Review
stack-recovery-hide = Hide
stack-recovery-unfinished = Unfinished
stack-recovery-needed = Needs recovery
stack-action-open = Open
stack-recovery-stack-missing = A stack that no longer exists
stack-join-ready = Join ready
stack-show-branches = Show branches
stack-hide-branches = Hide branches
stack-lane-expand = Expand
stack-lane-collapse = Collapse
stack-operations-and-restore = Operations and restore points
stack-restore-points-title = Restore points
stack-action-preview = Preview restack
stack-action-apply = Apply restack
stack-action-start = Start restack
stack-action-check-upstream = Check upstream merges
stack-action-submit-subtree = Preview subtree submission
stack-action-submit = Submit
stack-action-reparent = Reparent
stack-action-dismiss = Dismiss
stack-submission-title = Submission preview
stack-upstream-review = Review commits
stack-upstream-hide = Hide commits
stack-merge-matched-columns-0 = Branch commit
stack-merge-matched-columns-1 = Upstream commit
stack-merge-unmatched-columns-0 = Unmatched commits
stack-upstream-review-title = Upstream merge commits
stack-upstream-none = No upstream merges found
stack-upstream-incomplete = The upstream merge check could not cover every branch
stack-submit-rejected = The submission was rejected
stack-submit-uncertain = The submission may have partly completed; recover it from the unfinished operations
stack-submit-native-stack = native stack
stack-submit-lease-rejected = remote branch moved
stack-submit-provider-rejected = provider refused
stack-action-recover = Recover submission
job-recovering-submission = Recovering submission
stack-recover-failed = Could not recover the submission
stack-recovered = Submission recovered
stack-adopt-bind-warning = Stack adopted, pull requests not linked
stack-credential-warning = Warning during stack submission
stack-confirm-import-title = Import these stacks?
stack-confirm-import-warning = Branches moved into an imported stack leave their existing stack, and a stack left empty is removed.
stack-import-unverified = Some imported branches could not be verified
stack-confirm-submit-title = Submit these branches?
stack-confirm-submit-warning = Every listed branch is pushed to the remote and its pull request is created or updated.
job-previewing-submission = Previewing submission
job-submitting-stack = Submitting stack
job-checking-upstream = Checking upstream merges
job-reparenting-stack = Reparenting stack
stack-submission-preview-failed = Could not preview the submission
stack-submit-failed = Could not submit the stack
stack-upstream-check-failed = Could not check for upstream merges
stack-reparent-failed = Could not reparent the stack
stack-action-discard = Discard preview
stack-action-continue = Continue
stack-action-skip = Skip branch
stack-action-abort = Abort
stack-action-restore = Undo restack
stack-action-refresh-checkout = Refresh the stale worktree
stack-confirm-refresh-warning = Discard the files in that worktree and put it back on its branch? Uncommitted work there is lost.
stack-confirm-refresh = Discard and refresh
stack-trunk-unavailable = Trunk branch unavailable. Restore the branch or refresh the repository.
stack-repository-unavailable = Repository unavailable. Refresh or reopen it to see stacks.
stack-action-adopt = Adopt stack
stack-action-add = Add to stack
stack-action-checkout = Check out
stack-action-checkout-remote = Check out tip
stack-remote-load-failed = Remote stacks unavailable
stack-remote-code-unlinked = unlinked
stack-remote-code-failed = failed
stack-remote-ambiguous = Several remotes point at different provider repositories, so remote stacks are not shown.
stack-remote-not-synced = Pull requests of this repository have not been synced yet, so remote stacks are not shown.
stack-remote-incomplete = The synced pull request list is incomplete, so some remote stacks may be missing.
stack-action-review-merge = Review upstream merge
stack-action-adopt-tip = Adopt tip
stack-action-adopt-rewritten = Adopt rewritten tip
stack-action-open-diff = Diff
stack-action-open-pr = Open PR
stack-action-copy-name = Copy name
stack-no-pr = No pull request
stack-no-pull-request-yet = No pull request yet
stack-ci-none = No checks
stack-ci-pending = Queued
stack-ci-unknown = Unknown
stack-you-are-here = You are here
stack-pr-unavailable = PR unavailable
stack-action-rename = Rename stack
stack-action-create = Create stack
stack-action-plan = Plan a PR stack
stack-form-save-name = Save name
stack-action-show-commits = Commits
stack-action-hide-commits = Hide commits
stack-attention-title = Needs attention
stack-import-review = Import preview
stack-action-keep-existing = Keep in existing stack
stack-action-keep-imported = Move to imported stack
stack-membership-existing = Stays in its existing stack
stack-membership-imported = Moves to the imported stack
stack-imports = Import from another stack tool
stack-action-import = Import
stack-tool-gh-stack = gh-stack
stack-tool-graphite = Graphite
stack-tool-git-butler = GitButler
job-importing-stacks = Importing stacks
job-detecting-stack-imports = Detecting importable stacks
stack-import-failed = Could not import the stacks
stack-import-unsupported = A stack tool version cannot be imported
stack-import-detect-failed = Could not look for importable stacks
stack-rejected = Rejected candidates
stack-more-commits = Older commits are not listed
stack-name-placeholder = Stack name
stack-outcome-in-sync = On its parent
stack-outcome-parent-moved = Needs restack
stack-outcome-tip-moved = Tip moved externally
stack-outcome-both-moved = Parent and tip moved
stack-outcome-parent-merged = Parent merged
stack-outcome-conflicted = Conflicted
stack-outcome-orphaned = Orphaned
stack-outcome-join-blocked = Join blocked
stack-outcome-unknown = Not reconciled
stack-verdict-unchanged = Unchanged
stack-verdict-clean = Clean
stack-verdict-auto-resolved = Auto-resolved
stack-verdict-needs-resolution = Needs resolution
stack-verdict-join-diverged = Join tree diverged
stack-verdict-blocked = Blocked by upstream conflict
stack-review-approved = approved
stack-review-changes = changes requested
stack-review-required = review required
stack-checked-out = checked out
stack-unavailable-missing-branch = Branch is missing
stack-unavailable-missing-parent = Parent branch is missing
stack-unavailable-no-ancestor = No common ancestor with the parent
stack-operation-planned = Planned
stack-operation-running = Running
stack-operation-paused = Paused
stack-operation-completed = Completed
stack-operation-aborted = Aborted
stack-operation-failed = Failed
stack-kind-restack = Restack
stack-kind-submit = Submit
stack-kind-import = Import
stack-pause-conflict = conflict
stack-pause-join = join tree diverged
stack-pause-cancelled = cancelled
stack-restore-empty = No restore points yet.
stack-restore-not-loaded = Restore points have not loaded.
stack-timeline-note = Restore points are saved before restack operations.
stack-rail-footer = Stacks keep related branches in order from trunk to tip. Select a stack to inspect its branches.
stack-confirm-refresh-cancel = Leave the worktree alone
stack-no-native-stacks = 0 native stacks in this repository
stack-restore-removed-stack = a stack that no longer exists
stack-refused-invalid-ref = A saved restore ref has an invalid name and cannot be used.
stack-refused-operation-unavailable = The operation journal is gone, so this restore point cannot be safely replayed.
stack-refused-stack-unavailable = The stack was deleted, so this restore point cannot be replayed.
stack-refused-operation-mismatch = The operation no longer matches this stack restore point.
stack-refused-operation-unfinished = This restack did not finish, so its restore point cannot be replayed.
stack-refused-operation-in-flight = Another stack operation is running; finish it before restoring.
stack-refused-stack-changed = Stack changed
stack-refused-point-missing = A branch in this stack has no restore ref.
stack-refused-branch-missing = A branch in this stack no longer exists.
stack-refused-tip-diverged = A branch moved after this restack; restoring it would discard work.
stack-refused-checkout-stale = A worktree still holds the restacked files of a branch this restore already moved back.
stack-refused-checkout-stale-unrefreshable = A worktree still holds the restacked files of a branch this restore moved back. Check that branch out again there.
stack-refused-checkout-missing = A branch in this restore point is checked out in a locked worktree whose directory is missing. Restore or unlock that worktree first.
stack-refused-already-applied = This restore point has already been applied.
stack-confirm-apply-title = Restack this stack?
stack-confirm-apply-warning = Every branch in the previewed restack is rewritten onto its parent.
stack-confirm-abort-title = Abort this stack operation?
stack-confirm-abort-warning = Branches already rewritten are restored from the backup refs.
stack-confirm-adopt-rewritten-title = Adopt rewritten branches?
stack-confirm-adopt-rewritten-warning = These branches were rewritten outside GitVane. The stack records their new commits.
stack-confirm-restore-title = Restore the stack from this backup?
stack-confirm-restore-warning = Every branch in the restore point is reset to its recorded commit.
stack-refusal-no-selection = Select a stack first
stack-refusal-no-preview = Preview the restack before applying it
stack-refusal-rename = Enter the new stack name
stack-refusal-no-pause = The operation has no paused branch
stack-refusal-no-submission = Preview the submission before submitting it
stack-refusal-no-upstream = No upstream merge is waiting to be applied
stack-refusal-no-diff = The branch has no diff to open
stack-refusal-no-adoptable-tip = The branch tip cannot be adopted
stack-refusal-no-importable = No importable local stack was found.
stack-refusal-no-pr = The branch has no pull request
stack-refusal-unknown-row = That row is no longer listed
stack-refusal-ambiguous-adopt = This stack overlaps more than one saved stack
job-loading-stacks = Loading stacks
job-previewing-restack = Previewing restack
job-applying-restack = Restacking
job-continuing-restack = Continuing restack
job-skipping-restack = Skipping restack branch
job-starting-conflict-agent = Starting conflict agent
job-aborting-restack = Aborting restack
job-restoring-stack = Restoring stack backup
job-refreshing-checkout = Refreshing stale worktree
job-adopting-stack = Adopting stack
job-renaming-stack = Renaming stack
job-creating-stack = Creating stack
job-loading-stack-plan = Loading draft plan
job-saving-stack-plan = Saving draft plan
job-discarding-stack-plan = Discarding draft plan
job-checking-out-stack-branch = Checking out branch
job-adopting-tip = Adopting the branch tip
stack-load-failed = Could not read the stacks
stack-preview-failed = Could not preview the restack
stack-apply-failed = Could not restack
stack-continue-failed = Could not continue the restack
stack-skip-failed = Could not skip the branch
stack-conflict-agent-failed = Could not start the conflict agent
stack-conflict-agent-started = Conflict agent started
stack-abort-failed = Could not abort the restack
stack-refresh-checkout-failed = Checkout refresh stopped.
stack-restore-failed = Could not restore the stack
stack-adopt-failed = Could not adopt the stack
stack-rename-failed = Could not rename the stack
stack-create-failed = Could not create the stack
stack-checkout-failed = Could not check out the branch
stack-adopt-tip-failed = Could not adopt the branch tip
stack-done = Stack updated
stack-restack-alert-detail = Needs restack. A restore point is saved first.
stack-mode-native = Layers
stack-mode-tree = Tree
stack-mode-overview = Overview
stack-provenance-native = Native
stack-provenance-imported = Imported
stack-sync-behind-main = Behind main
stack-action-submit-stack = Submit stack
stack-action-submit-more = Submit…
stack-menu-tooltip = More stack actions
stack-never-refreshed = Waiting for first refresh
stack-column-lane = Graph
stack-column-branch = Branch
stack-column-layer = Layer
stack-column-pull-request = Pull request
stack-column-ci = CI
stack-column-sync = Against parent
stack-details-title = Branch details
stack-field-state = State
stack-field-frozen = Frozen
stack-field-parent = Parent
stack-field-fork-point = Fork point
stack-field-tip = Tip
stack-field-children = Children
stack-field-descendants = Descendants
stack-field-base = PR base
stack-field-ahead-behind = Ahead / behind parent
stack-action-restack-subtree = Restack subtree
stack-walk-previous = Previous
stack-walk-next = Next
job-previewing-subtree-restack = Previewing subtree restack
stack-submit-uncertain-guidance = Check remote branches and pull requests before retrying. Delivery has not been confirmed.
stack-pauses = Paused branches
stack-pause-detail = Pause detail
stack-steps = Last operation steps
stack-clean-up-section = Restack leftovers
stack-action-clean-up = Clean up
stack-action-select-pause = Select
stack-action-resolve = Resolve conflicts
stack-action-resolve-with-agent = Resolve with agent
stack-action-reject-proposal = Reject proposal
stack-conflict-agent-entry = Conflict agent
stack-conflict-agent-unavailable = No signed-in model account is eligible to run the conflict agent.
stack-conflict-agent-running = The agent is resolving this conflict.
stack-agent-proposal = Agent proposal
stack-agent-ours = keep ours
stack-agent-theirs = keep theirs
stack-refusal-no-agent-proposal = The agent has not proposed a resolution yet
job-checking-conflict-agent = Checking the conflict agent
job-following-conflict-agent = Conflict agent resolving
job-accepting-agent-proposal = Applying the agent proposal
job-rejecting-agent-proposal = Discarding the agent proposal
stack-conflict-agent-check-failed = Could not check the conflict agent
stack-conflict-agent-run-failed = The conflict agent did not finish
stack-agent-accept-failed = Could not apply the agent proposal
stack-agent-reject-failed = Could not discard the agent proposal
stack-refusal-no-worktree = The paused branch has no usable worktree
stack-pause-worktree = Worktree
stack-pause-conflicted = Conflicted paths
stack-pause-diverged = Rebuilding this merge would change its content
stack-pause-blocked = Blocked descendants
stack-anchor-decline = Paused by a rewritten upstream, not by a plain content conflict
stack-anchor-reparent-next = The parent has fully landed on the trunk, so reparenting this branch onto the merged upstream avoids replaying it against a rewritten base.
stack-anchor-no-reparent = Reparenting is not offered: the parent has not fully landed on the trunk. Land the rest of it, then restack.
stack-step-outside-subtree = Outside subtree
stack-operation-failed-line = A stack operation failed
stack-tier-replayed = Replayed
stack-tier-auto-resolved = Auto-resolved
stack-tier-structural = Structurally merged
stack-step-pending = Pending
stack-step-dispatching = Dispatching
stack-step-applied = Applied
stack-step-not-applied = Not applied
stack-step-diverged = Diverged
stack-step-uncertain = Uncertain
stack-step-rolled-back = Rolled back
stack-step-skipped = Skipped
stack-step-ref-update = Update ref
stack-step-push = Push
stack-step-retarget-base = Retarget base
stack-step-record-import = Record import
stack-step-lease-push = Lease push
stack-step-create-pr = Create PR
stack-step-retarget-pr-base = Retarget PR base
stack-step-unstack-pr = Unstack PR
stack-step-add-native = Add to native stack
stack-step-create-native = Create native stack
stack-collapse-badge = Parent rewritten
stack-anchor-declined-badge = Anchor declined
stack-projection-title = Provider projection
stack-projection-native = Native chains
stack-projection-base = Base chains
stack-provider-actions-title = Provider actions
stack-preview-stays = Stays
stack-preview-leaves = Leaves the stack
stack-preview-conflict = Conflict
stack-preview-nothing = Nothing to restack: the stack already matches its bases
stack-remote-absent = Absent on remote
stack-remote-unavailable = Remote tip unavailable
stack-merge-kind-commit = Merge commit
stack-merge-kind-rebase = Rebase
stack-merge-kind-squash = Squash
stack-action-continue-scan = Check the rest
stack-action-land = Land stack
stack-refusal-landing-waiting = A landing is still waiting. Open its stack and press Stop landing before you start another
stack-action-stop-landing = Stop landing
stack-action-forget-landing = Forget landing
stack-land-remembered = A stack landing is not finished
stack-recall-failed = Could not read a remembered stack landing
stack-forget-landing-failed = Could not forget the stack landing
job-recalling-landings = Reading stack landings
job-forgetting-landing = Forgetting the stack landing
stack-landing-stopped-here = Landing stopped. A pull request already in the merge queue stays there
stack-landing-stopped-by-dequeue = Landing stopped, because its pull request is being taken out of the merge queue
stack-land-under-way-note = A landing is under way: its lowest layer is already in the merge queue. Confirm to carry on from it.
job-reading-queued-layer = Reading the queued pull request
stack-read-layer-failed = Could not read the queued pull request
stack-action-continue-land = Continue landing
stack-action-confirm-land = Land
stack-land-title = Land this stack?
stack-land-queue-note = The trunk needs a merge queue: the bottom layer leaves the stack and the queue merges it. Continue landing after it merged.
stack-land-contained-note = The trunk already holds these branches. Their open pull requests are closed out from the bottom up.
job-previewing-land = Previewing stack landing
job-landing-stack = Landing the stack
stack-land-preview-failed = Could not preview landing the stack
stack-land-failed = Could not land the stack
stack-land-stopped = Landing the stack stopped
stack-land-merged = Merged
stack-land-closed = Closed
stack-land-not-merged = Not merged
stack-land-uncertain = Uncertain
stack-land-pending = Waiting
stack-land-stopped-chip = Stopped
stack-land-unstack = leaves the native stack
stack-land-enqueue = joins the merge queue
stack-land-close = is closed
stack-land-no-writes = No pull request is changed
stack-action-mark-merged = Mark as merged
stack-confirm-mark-merged-title = Mark this layer as merged?
stack-confirm-mark-merged-warning = Only do this if the trunk already has this change. The layer leaves the stack and the next restack replays the layers above without it.
job-marking-merged = Marking the layer as merged
stack-mark-merged-failed = Could not mark the layer as merged
stack-plan-draft-row = Draft plan
stack-plan-saved-badge = Saved draft
stack-plan-back = Back to stacks
stack-plan-discard = Discard
stack-plan-name-label = Stack name
stack-plan-branch-label = Branch name
stack-plan-title-label = Pull request title
stack-plan-add-layer = Add layer
stack-plan-source-existing = Existing branch
stack-plan-source-commits = Commits
stack-plan-source-empty = New empty branch
stack-plan-pick-branch = Choose a branch
stack-plan-pick-commits = Newest commits
stack-plan-ready = Ready
stack-plan-needs-attention = Needs attention
stack-plan-not-ready = Resolve the layers that need attention
stack-plan-discard-title = Discard the draft plan?
stack-plan-discard-warning = The planned layers are deleted. No branch in the repository changes.
stack-plan-discard-subject = Draft plan
stack-plan-last-layer = A plan needs at least one layer
stack-plan-no-repository = Open a repository to plan a stack
stack-plan-load-failed = Could not read the draft plan
stack-plan-save-failed = Could not save the draft plan
stack-plan-discard-failed = Could not discard the draft plan
stack-action-open-stack = Open stack
branches-kept-old = Other branches still have the old commits
branches-above-failed = Could not check the branches built on this one
stack-checkouts-refreshed = {$count ->
    [one] 1 worktree put back on its branch.
   *[other] {$count} worktrees put back on their branches.
}
stack-restore-label = Before restack · {$stack}
stack-restore-untimed-label = Before restack · {$id} · {$stack}
stack-restore-timed-label = Before restack · {$age} · {$stack}
stack-recovery-count = {$count ->
    [one] {$count} stack operation needs recovery.
   *[other] {$count} stack operations need recovery.
}
stack-folded = +{$count} folded
stack-reparented = {$child} now sits on {$base} in this stack. Preview a restack to move its commits.
stack-branch-count = {$count ->
    [one] {$count} branch
   *[other] {$count} branches
}
stack-upstream-merged = {$upstream} merged upstream: reparent {$child} off {$parent}
stack-restack-alert = {$count ->
    [one] {$count} layer is behind its parent
   *[other] {$count} layers are behind their parent
}
stack-provenance-discovered = Discovered from {$provider}
stack-updated = Updated {$relative}
stack-pull-request-line = Pull request #{$number}
stack-ahead-behind = {$ahead} ahead, {$behind} behind
stack-membership-detail = {$keep} (existing: {$existing}, imported: {$imported})
stack-candidate-overlap = Overlaps saved stack: {$names}
stack-preview-waits = Waits for {$branch}
stack-more-conflicts = and {$count} more
stack-land-retarget = moves its base to {$trunk}
stack-land-later = {$action}, after the layer below
stack-land-stop = Then it stops: {$reason}
stack-mark-merged-subject = {$branch}, merged at commit {$head} into {$trunk}
stack-land-target = Onto {$trunk}. Landing cannot be undone here.
stack-pause-diverged-detail = The original merge left this content out on purpose. Restore the exclusion here, or continue to accept the rebuilt merge. {$paths}
stack-plan-layer-label = Layer {$number}
stack-plan-base-label = Based on {$base}
stack-candidate-addition = Adds 1 branch on {$parent}
stack-column-local-tip = Local tip
stack-column-lease-fence = Lease fence
stack-column-observed-remote-tip = Observed remote tip
stack-column-pr-base = PR base
stack-column-number = #
stack-action-history = Show in graph
stack-action-adopt-into = Update saved stack
stack-action-preview-submission = Preview submit
stack-frozen-value = Frozen by the foreign tool
stack-action-accept-proposal = Accept proposal
stack-plan-title-placeholder = Defaults to the branch name
stack-plan-move-up = Move layer up
stack-plan-move-down = Move layer down
stack-plan-remove-layer = Remove layer
stack-failure-remote-ahead = { $summary }: the remote has commits on { $branch } that your branch does not have. Fetch and add them first.
stack-failure-ambiguous-request = { $summary }: { $branch } has more than one open pull request. Close the extra one first.
stack-failure-base-unavailable = { $summary }: { $branch }, the branch below this stack, is not published. Push it or open its pull request first.
stack-removed-with = removed stack with { $first }
stack-removed-with-more = removed stack with { $first } and { $others } more
stack-restore-show-branches = { $count ->
    [one] Show { $count } branch
   *[other] Show { $count } branches
}
stack-restack-layers = { $count ->
    [one] Restack { $count } layer
   *[other] Restack { $count } layers
}
stack-ci-passed = { $passed }/{ $total } passed
stack-ci-cancelled = { $cancelled }/{ $total } cancelled
stack-ci-failed = { $failed }/{ $total } failed
stack-ci-running = { $settled }/{ $total } running
stack-layers-on = { $count ->
    [one] { $count } layer on { $trunk }
   *[other] { $count } layers on { $trunk }
}
stack-built-on-text = Built on { $trunk }
stack-fork-point = fork point { $fork }
stack-diffstat = { $count ->
    [one] { $count } file +{ $additions } -{ $deletions }
   *[other] { $count } files +{ $additions } -{ $deletions }
}
stack-empty-import-sources-text = Import reads { $graphite }, { $gh } and { $butler } metadata; local branch chains are detected.
stack-import-unsupported-text = This { $tool } version ({ $found }) cannot be imported.
stack-import-heading-text = Import your { $tool } stack
stack-import-handoff-text = Now managed by GitVane; { $name } metadata was left unchanged; further { $name } changes are not picked up.
stack-import-stacks = { $count ->
    [one] { $count } stack to import
   *[other] { $count } stacks to import
}
stack-import-frozen = { $count ->
    [one] { $count } branch frozen by the foreign tool. Import keeps the source tool’s Frozen label and leaves these branch refs unchanged.
   *[other] { $count } branches frozen by the foreign tool. Import keeps the source tool’s Frozen label and leaves these branch refs unchanged.
}
stack-import-membership-note = { $count ->
    [one] This branch is already in a GitVane stack. Choose which membership to keep.
   *[other] These { $count } branches are already in a GitVane stack. Choose which membership to keep.
}
stack-remote-detail = { $count ->
    [one] Remote only: { $count } open pull request
   *[other] Remote only: { $count } open pull requests
}
stack-import-subject-moves = { $label }: { $stacks }, moves { $names }
stack-count-text = { $count ->
    [one] { $count } stack
   *[other] { $count } stacks
}
stack-import-reason-no-remote = no remote
stack-import-reason-unsupported-remote = unsupported remote
stack-import-reason-no-matching-account = no matching account
stack-import-reason-no-matching-repository = no matching repository
stack-import-reason-no-matching-request = no matching request
stack-import-reason-base-mismatch = base mismatch
stack-import-reason-ambiguous = ambiguous
stack-import-reason-provider-unavailable = provider unavailable
stack-import-reason-rate-limited = rate limited
stack-import-reason-unauthorized = unauthorized
stack-import-reason-forbidden = forbidden
stack-import-reason-server-error = server error
stack-import-reason-not-found = not found
stack-first-rejection = first rejection: { $first }
stack-inconsistent-bindings = inconsistent bindings: { $names }
stack-not-attempted = not attempted: { $names }
stack-uncertain-detail = uncertain: { $branch }
stack-confirmed-detail = confirmed: { $names }
stack-anchor-partially-merged = Part of the parent branch was rewritten onto the trunk, so this replays commit by commit from { $base }, hence the conflicts.
stack-anchor-rebase-merged = The parent landed by rebase with no safe anchor: replayed commit by commit from { $base }, hence the conflicts.
stack-anchor-fork-unpaired = This branch's fork commit is not on the trunk: replayed commit by commit from { $base }, hence the conflicts.
stack-anchor-recovered = The parent was rewritten: replayed against the equivalent commit { $anchor } instead of the merge base { $base }.
stack-anchor-unreliable = The parent was rewritten and nothing reliable replaces merge base { $base }. Review this restack carefully.
stack-submit-push = Push { $branch }
stack-submit-create-pr = Create PR for { $branch } targeting { $target }
stack-submit-retarget = Retarget { $branch }
stack-submit-unstack = Remove { $branch } from its native stack
stack-submit-add-native = Add { $branch } to its native stack
stack-preview-leaving = { $branch } is merged and leaves the stack.
stack-also-merges-text = also merges { $names }
stack-preview-moves = { $count ->
    [one] { $count } branch moves
   *[other] { $count } branches move
}
stack-preview-conflicts = { $count ->
    [one] { $count } conflict
   *[other] { $count } conflicts
}
stack-preview-no-conflicts = { $moves }, no conflicts
stack-preview-waits-it = { $count ->
    [one] { $count } branch waits for it
   *[other] { $count } branches wait for it
}
stack-preview-waits-them = { $count ->
    [one] { $count } branch waits for them
   *[other] { $count } branches wait for them
}
stack-preview-stays-text = { $count ->
    [one] { $count } stays as it is.
   *[other] { $count } stay as they are.
}
stack-preview-no-pushes = No pull request branch needs a push.
stack-preview-pushes-text = { $count ->
    [one] { $count } branch needs a push.
   *[other] { $count } branches need a push.
}
stack-land-queued-place = Queued, place { $position }
stack-land-queued-text = Queued
stack-retarget-step = Update the pull request base of { $branch } to { $target } in its provider (not automated yet).
stack-merge-summary-kind = Merge kind: { $kind }
stack-merge-summary-matched = { $count } matched
stack-merge-summary-unmatched = { $count } unmatched
stack-agent-merged = { $count ->
    [one] { $path }: merged content, { $count } byte
   *[other] { $path }: merged content, { $count } bytes
}
