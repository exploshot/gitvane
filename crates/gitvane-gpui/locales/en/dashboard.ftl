dashboard-fetch-all = Fetch all
queue-title = For you
queue-filter-all = All
queue-filter-reviews = Reviews
queue-filter-plans = Plans and agents
queue-filter-sync = Sync
queue-label-plan = Plan needs you
queue-label-remote = Remote closed
queue-label-review = Review requested
queue-label-checks = Checks failing
queue-label-conflicts = Merge conflicts
queue-label-agent = Agent finished
queue-label-agent-asks = Agent asks
queue-label-agent-needs-you = Agent needs you
queue-label-behind = Behind remote
queue-label-missing = Repository missing
relocate-repository = Locate
queue-empty = Nothing needs you right now.
queue-empty-group = Nothing in this group.
queue-loading = Checking repositories…
queue-source-pull-requests = Pull requests
queue-action-inbox = Open inbox
queue-action-failure = View failure
queue-action-reconnect = Reconnect
queue-action-plan = Open plan
queue-action-runs = Open runs
queue-action-repository = Open repository
queue-footer-loading = Pull request counts are loading
queue-footer-unavailable = Pull request counts are unavailable
queue-connect-line = Connect an account to see pull requests
no-repository-reason = Open or clone a repository first.
inbox-empty-reason = Open a repository or connect an account first.
remove-from-recents = Remove
pin-repository = Pin repository
unpin-repository = Unpin repository
pin-failed = Could not change the repository pin.
pin-dropped = Pin dropped: the recent list is full.
pins-load-failed = Could not load pinned repositories.
repositories-title = Repositories
sort-activity = Activity
sort-name = Name
state-clean = Clean
state-checking = Checking
state-stale = Stale
state-session-closed = Session closed
state-session-live = Session open
activity-title = Activity
activity-programmes = Programmes
activity-runs = Agent runs
activity-programmes-loading = Loading programmes…
activity-programmes-failed = Programmes could not be loaded.
activity-runs-failed = Agent runs are unavailable.
activity-programmes-unloaded = Open the Programme tab to load programmes.
activity-programmes-empty = No programmes yet.
activity-runs-loading = Loading agent runs…
activity-runs-unloaded = Open a repository to see its agent runs.
activity-runs-empty = No agent runs.
activity-active = Active
queue-stale-age = Stale, checked { $checked_at }
pull-chip = Pull { $count }
state-changed = { $count } changed
queue-review-text = { $count ->
        [one] { $count } pull request is
       *[other] { $count } pull requests are
    } waiting for your review
queue-behind-text = { $head } is { $count } behind its upstream
queue-checks-text = { $title }: { $failed ->
        [one] { $failed } check failing
       *[other] { $failed } checks failing
    }
queue-plan-text = { $title }: { $needs_you ->
        [one] { $needs_you } needs you
       *[other] { $needs_you } need you
    }
queue-agent-text = { $title } finished
queue-agent-asks-text = { $calls ->
        [one] { $title } waits to use a tool
       *[other] { $title } waits to use tools: { $calls } calls
    }
queue-footer = { $review ->
        [one] { $review } pull request needs your review
       *[other] { $review } pull requests need your review
    } · { $authored ->
        [one] { $authored } is yours
       *[other] { $authored } are yours
    }
plan-steps = { $done } of { $total } steps
