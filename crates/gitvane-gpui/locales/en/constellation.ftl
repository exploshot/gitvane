job-loading-constellation = Analysing the review
constellation-load-failed = Could not load the review analysis
review-mode-files = Files
review-mode-constellation = Constellation
constellation-fit = Fit to content
canvas-zoom-reset = Reset zoom to 100%
constellation-fit-width = Fit
constellation-fit-width-hint = Fit the open stack to the canvas width
constellation-previous = Previous node
constellation-next = Next node
constellation-absent = No review analysis is available for this pull request
constellation-failed = The review analysis could not be prepared
constellation-analyse = Analyse
constellation-unlinked = No local repository is linked to this pull request's repository
constellation-unlinked-detail = Open the repository once so it can be linked, then analyse again
constellation-open-repository = Open repository
constellation-retry = Try again
constellation-failed-detail = Refresh the review to try again
constellation-reviewed-expand = ▸ Expand
constellation-fold-open = ▾ Collapse
constellation-hunk-collapse = ▴ Show fewer lines
constellation-note-pending = Pending
constellation-linked = {$hunks ->
    [one] {$hunks} linked hunk
   *[other] {$hunks} linked hunks
}
review-mode-fit = How it fits together
fit-found-in-code = found in the code
fit-this-side = This side
fit-loading = Reading how the changes fit together
fit-no-changes = No changes to show
fit-close = Close
fit-failed = Could not show how the changes fit together
fit-working-folder = Working folder
fit-save-failed = The suggestions could not be kept
fit-ask = Ask the AI help
fit-asking = Asking the AI help what else belongs together
fit-ask-failed = Could not get suggestions
fit-confirm = Confirm
fit-remove = Remove
fit-open-first = Open first place
fit-open-second = Open second place
fit-said-by-agent = said by the agent
fit-confirmed = said by the agent, confirmed by you
fit-none-suggested = No suggestion held
fit-more = {$count ->
    [one] {$count} more connection
   *[other] {$count} more connections
}
constellation-analysing-resolving = Analysing the review: resolving the pull request
constellation-analysing-preparing = Analysing the review: preparing the repository
constellation-analysing-ordering = Analysing the review: ordering changes
constellation-analysing-building = Analysing the review: building stacks
constellation-analysing-saving = Analysing the review: saving stacks
constellation-analysing-reading = Analysing the review: reading changed files
constellation-show-hunks = { $count ->
    [one] ▸ Show all { $count } hunk
   *[other] ▸ Show all { $count } hunks
}
constellation-stack-hunks = { $count ->
    [one] { $count } hunk in this stack
   *[other] { $count } hunks in this stack
}
constellation-open-diff = Open the full file diff
constellation-show-lines = { $count ->
    [one] ▾ Show { $count } more line
   *[other] ▾ Show { $count } more lines
}
relation-uses = uses
relation-imports = imports
relation-tests = tests
relation-generated = generated
relation-configures = configures
relation-sibling = sibling
fit-part-count = { $count ->
    [one] { $count } part
   *[other] { $count } parts
}
fit-link-from = from { $step } · { $relation }
fit-link-to = to { $step } · { $relation }
fit-gap-unconnected = Nothing found that connects this part
fit-gap-unused = Nothing found that uses this part
fit-gap-untested = Nothing found that tests this part
fit-dropped-count = { $count ->
    [one] { $count } suggestion not shown: place or text not found
   *[other] { $count } suggestions not shown: place or text not found
}
