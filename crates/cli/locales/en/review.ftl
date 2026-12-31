review-draft-saved = review draft saved
review-submitted = review submission completed
review-unconfirmed = review submission is unconfirmed; reconcile or discard the draft
review-created = local review created
review-comment-saved = local review comment saved
review-runs-unreadable = unreadable runs skipped
review-runs-unavailable = agent runs not available
review-draft-invalid = review draft payload is invalid
review-draft-input-required = review draft requires --payload or a lifecycle command
review-draft-input-conflict = review draft payload cannot be combined with a lifecycle command
review-submission-invalid = review submission payload is invalid
review-file-line-required = file and line must be supplied together
review-missing = local review was not found
review-clock-invalid = system clock cannot represent review comment time
review-identity-invalid = review identity is invalid
review-scope-invalid = review analysis scope is invalid
review-diff-unavailable = review diff is unavailable
review-progress-unavailable = review precompute progress is unavailable
review-files-count = { $count ->
    [one] { $count } files
   *[other] { $count } files
 }
review-fit-found = found in the code
review-fit-without-head = The exact lines need the head commit in the repository of the current folder
review-fit-unconnected = nothing found that connects it
review-fit-unused = nothing found that uses it
review-fit-untested = nothing found that tests it
review-fit-from = from
review-fit-to = to
review-fit-at = at { $place }
review-fit-more = { $count ->
    [one] { $count } more connections
   *[other] { $count } more connections
 }
review-auto-remote = automatic reviews are local-only; set them with gv on this computer
review-auto-account-person = Antigravity needs an API key account for runs you do not start
review-auto-app-note = The GitVane app starts the reviews; gv only changes the settings.
review-auto-cost-note = Reviews use your own model account, up to two agent runs per review, and the code of the pull request is sent to that model service. These settings apply to this computer only.
review-anchor-hash-invalid = review anchor hash request is invalid
review-reconciliation-invalid = review reconciliation payload is invalid
review-no-open-draft = the pull request has no open review draft
review-draft-shown = { $count ->
    [one] { $draft } { $revision } ({ $count } comments)
   *[other] { $draft } { $revision } ({ $count } comments)
 }
review-comment-deleted = review comment deleted
review-draft-discarded = review draft discarded
review-draft-confirmed = review draft submission confirmed
review-draft-reopened = review draft reopened
review-mark-invalid = review mark request is invalid
review-mark-count = { $count ->
    [one] { $count } review marks
   *[other] { $count } review marks
 }
review-local-invalid = local review request is invalid
review-local-repository-mismatch = local review request targets a different repository
review-local-vm-unavailable = local check microVM unavailable
review-provider-repository-invalid = provider review repository is invalid
review-provider-submission-invalid = provider review submission is invalid
review-provider-job-log-invalid = provider review job log request is invalid
review-confirmation-invalid = provider review confirmation token is invalid
review-confirmation-mismatch = provider review confirmation token names another submission
review-head-changed = provider review head changed before submission
review-action-unavailable = provider review action is unavailable
review-files-base-unknown = the provider names no base commit for this review
review-files-local = local comparison
review-files-path-unreadable = the repository path is not UTF-8
review-files-left-out = not every changed file is listed
review-thread-anchor-invalid = a thread needs either --file or --line with --side, and --start-line only with --line
review-body-unreadable = the review comment body file could not be read
review-body-empty = the review comment body is empty
review-body-too-large = the review comment body is too large
review-value-unnamed = review comment value has no command line name
review-delete-pending-warning = on GitHub this deletes the whole pending review and its drafted comments
