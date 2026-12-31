stack-header-left = LEFT
stack-header-right = RIGHT
stack-header-path = PATH
stack-header-worktree = WORKTREE
stack-header-reason = REASON
stack-header-files = FILES
stack-header-paths = PATHS
stack-header-name = NAME
stack-header-id = ID
stack-header-trunk = TRUNK
stack-header-nodes = NODES
stack-header-overlaps = OVERLAPS
stack-header-branches = BRANCHES
stack-header-pull-requests = PULL REQUESTS
stack-header-tip = TIP
stack-header-branch = BRANCH
stack-header-title = TITLE
stack-header-source = SOURCE
stack-header-base = BASE
stack-header-pr = PR
stack-header-state = STATE
stack-header-child = CHILD
stack-header-parent = PARENT
stack-header-primary = PRIMARY
stack-header-current-tip = CURRENT TIP
stack-header-verdict = VERDICT
stack-header-operation = OPERATION
stack-header-status = STATUS
stack-header-order = ORDER
stack-header-action = ACTION
stack-header-head = HEAD
stack-header-current-base = CURRENT BASE
stack-header-stack = STACK
stack-header-entity = ENTITY
confirmation-token = Confirmation token: { $token }
stack-overlaps-title = Worktree overlaps
stack-overlaps-unavailable = Unavailable worktrees
stack-overlaps-truncated = Truncated worktrees
stack-list-title = Stacks
stack-list-repository-unavailable = Repository unavailable; showing saved stacks.
stack-unnamed = Unnamed stack
stack-candidates-title = Discovered candidates
stack-remote-candidates-title = Remote-only stack candidates
stack-remote-candidates-gap = remote-only candidates unavailable: { $reason }
stack-rejections-title = Rejected local stack candidates
stack-show-title = Stack { $stack } (trunk { $trunk })
stack-stale-moved = stored tip differs from live ref: { $branch } (stored { $oid })
stack-stale-missing = live ref is missing: { $branch } (stored { $oid })
stack-created = created stack { $stack }
stack-plan-absent = no stack plan draft
stack-plan-discarded = discarded stack plan draft
stack-plan-not-discarded = no stack plan draft to discard
stack-plan-title = Stack plan { $name }
stack-plan-source-empty = empty
stack-plan-source-existing = existing { $branch }
stack-plan-source-commits = { $count ->
    [one] { $count } commits
   *[other] { $count } commits
 }
stack-plan-valid = validation: valid
stack-plan-layer = layer { $number }: { $fault }
stack-plan-validation = validation: { $line }
stack-bindings-title = Provider bindings
stack-bound = { $count ->
    [one] bound { $count } provider pull request(s) for stack { $stack }
   *[other] bound { $count } provider pull request(s) for stack { $stack }
 }
stack-deleted = deleted stack { $stack }
stack-preview-title = Restack preview
stack-before-title = Current topology
stack-verdicts-title = Node verdicts
stack-tip-unavailable = unavailable
stack-conflicts-in = { $branch } conflicts in:
stack-conflicts-more = and { $count } more
stack-leaves = { $branch } is merged and leaves the stack
stack-operation-line = operation { $operation } for stack { $stack }: { $state }
stack-restore-points-title = Restore points
stack-restored-refs = { $count ->
    [one] restored { $count } ref(s) for operation { $operation }
   *[other] restored { $count } ref(s) for operation { $operation }
 }
stack-submission-title = Stack submission preview
stack-submission-push = push branch
stack-submission-create = create pull request to { $branch }
stack-submission-retarget = update base to { $branch }
stack-submission-unstack = remove from provider stack
stack-submission-add = add to provider stack
stack-submission-native = create provider stack
stack-submitted = submitted stack operation { $operation }
stack-land-title = Stack land preview
stack-land-queue-note = The trunk requires a merge queue. Confirming, and each later land-recover, handles one layer from the bottom: it leaves the native stack, moves the pull request's base onto the trunk and adds it to the queue, which merges it. `gv pr dequeue` takes a queued pull request out again and so stops the landing.
stack-land-under-way = A landing is under way: #{ $number } is already in the merge queue, and confirming carries on from it.
stack-land-unstack = #{ $number } leaves the native stack
stack-land-retarget = #{ $number } moves its base to the trunk
stack-land-enqueue = #{ $number } joins the merge queue
stack-land-close = #{ $number } is closed
stack-land-later = (after the layer below is merged)
stack-land-stops = Then it stops: { $reason }
stack-land-result-title = Stack land result
stack-land-recover-with = Recover with land-recover: { $failure }
stack-land-unmerged = Some pull requests are not merged; land-recover reads them again and, with a merge queue, queues the next layer.
stack-land-recovery-token = Recovery token: { $token }
stack-land-forgotten = Forgot the landing of stack { $stack }
stack-land-remembered = This computer remembers a landing of this stack; confirming carries on from it.
stack-land-merged = Already merged:{ $numbers }
stack-warning = warning: { $warning }
stack-invalid-json = invalid stack JSON payload: { $error }
stack-id-mismatch = stack payload id does not match requested id
stack-invalid-links = invalid provider links JSON payload: { $error }
stack-ambiguous-parent = the branch has more than one stack parent; pass --base
stack-no-remote-candidates = no remote-only stack candidates are linked to this repository
stack-background-failed = background task did not complete: { $error }
stack-submit-token-invalid = stack submission confirmation token is invalid
stack-submit-token-mismatch = stack submission confirmation token names another stack
stack-submit-rejected = stack submission stopped on a rejected write: { $operation }
stack-submit-uncertain = stack submission stopped on an uncertain write: { $operation }
stack-submit-operation-missing = no uncertain submission exists for this stack
stack-land-token-invalid = stack land confirmation token is invalid
stack-land-token-mismatch = stack land confirmation token names another stack
stack-bind-token-invalid = stack provider binding confirmation token is invalid
stack-bind-token-mismatch = stack provider binding confirmation token names another stack
stack-update-without-change = give either a payload or a branch to mark as merged
stack-adopt-trunk-remedy = rerun with the trunk branch used for discovery: gv stack adopt { $candidate } --trunk-branch <trunk>
stack-adopt-rewritten-remedy = if the rewrite is intended, run `gv stack sync { $stack } --adopt-rewritten { $branch }`
stack-token-without-submit = token options apply only with --submit
stack-invalid-plan = invalid stack plan JSON payload: { $error }
stack-recovery-token-invalid = invalid stack recovery confirmation token
stack-recovery-token-stale = stack recovery confirmation no longer matches the repository
stack-invalid-edge = invalid stack edge JSON: { $error }
stack-invalid-choices = invalid stack membership choices JSON: { $error }
stack-restore-point-missing = stack restore point is unavailable
stack-restore-point-refused = stack restore point is not restorable
stack-import-session = provider session is unavailable for import
stack-revision = stack revision { $revision }
stack-dropped-title = Dropped entity changes
stack-dropped-reviewed = dropped change { $id } reviewed: { $reviewed }
stack-branches-title = Stack branches
stack-incomplete-title = Incomplete stack operations
stack-recoverable-title = Recoverable stack operations
stack-import-preview = { $stacks ->
    [one] { $stacks } imported stack(s)
   *[other] { $stacks } imported stack(s)
 }, { $items } unimportable item(s)
stack-import-none = no foreign stack found
stack-imported = imported { $imported } stack(s), rewrote { $rewritten } stack(s)
stack-projection = stack { $stack }: { $count } provider chain(s)
stack-navigation = stack { $stack } branch { $branch }: { $position } of { $total }
stack-detection = merge detection: { $detection }
stack-reparent = reparent { $branch } -> { $upstream }: { $detection }
stack-refreshed = { $count ->
    [one] refreshed { $count } checkout(s) for operation { $operation }
   *[other] refreshed { $count } checkout(s) for operation { $operation }
 }
stack-restore-preview = { $count ->
    [one] restore operation { $operation }: { $count } branch(es)
   *[other] restore operation { $operation }: { $count } branch(es)
 }
