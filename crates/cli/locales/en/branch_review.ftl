branch-review-verdict-recorded = Recorded verdict { $verdict }
branch-review-resolved = Resolved thread { $thread }
branch-review-reopened = Reopened thread { $thread }
branch-review-reanchored = { $count ->
    [one] { $count } thread(s) re-anchored to this head
   *[other] { $count } thread(s) re-anchored to this head
 }
branch-review-outdated = { $count ->
    [one] { $count } thread(s) outdated
   *[other] { $count } thread(s) outdated
 }
branch-review-stale = { $count ->
    [one] { $count } thread(s) on unavailable heads hidden
   *[other] { $count } thread(s) on unavailable heads hidden
 }
