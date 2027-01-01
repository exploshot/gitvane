job-loading-dependencies = Loading dependency analysis
dependency-failed = Dependency analysis failed
dependency-status-clear = No known problem
dependency-status-vulnerable = Known vulnerabilities found
dependency-status-unknown = Vulnerability status unknown
dependency-status-unsupported = This dependency source cannot be analysed
dependency-status-stale = Advisory data is out of date
dependency-status-not-checked = Advisory data is not downloaded yet
dependency-status-path-unavailable = Repository path unavailable
dependency-status-repository-unavailable = Repository unavailable
dependency-status-revision-unavailable = Revision not available locally
dependency-status-manifest-unreadable = This manifest could not be read
dependency-status-absent = Advisory data is unavailable
dependency-status-invalid = Advisory data is invalid
dependency-no-advisories = no known problem
job-loading-dependency-detail = Loading dependency details
job-scanning-dependencies = Scanning dependencies online
job-syncing-advisory-corpus = Syncing advisory corpus
job-refreshing-advisory-corpus = Keeping advisory corpus fresh
dependency-detail-failed = Dependency details could not be loaded
dependency-sync-failed = Advisory corpus sync failed
dependency-detail-close = Close dependency details
dependency-pinned = Pinned
dependency-no-findings = No advisory records returned
dependency-affected-versions = Exact affected versions
dependency-unknown = unknown
dependency-fixed-in = Fixed in
dependency-rejected-records = Rejected advisory records
dependency-range-fixed = fixed
dependency-range-last-affected = last affected (inclusive)
dependency-range-limit = upper limit (exclusive)
dependency-range-semver = Semantic version
dependency-range-ecosystem = Ecosystem version
dependency-base-evidence = Base revision advisory evidence
dependency-head-evidence = Head revision advisory evidence
dependency-major-upgrade = Major upgrade available
dependency-compare-title = Compared with parent revision
dependency-evidence-title = Advisory evidence
dependency-corpus-title = Advisory corpus
dependency-withdrawn = withdrawn
dependency-release-unknown = Release information unavailable
dependency-release-offline = Release information unavailable offline
dependency-release-unsupported = Release information unsupported
dependency-severity-unavailable = Severity unavailable
dependency-scale-cvss3 = CVSS 3
dependency-scale-cvss4 = CVSS 4
dependency-scale-ecosystem = Ecosystem severity
dependency-fresh = fresh
dependency-stale = stale
dependency-absent = absent
dependency-invalid = invalid
dependency-introduced = Introduced advisories
dependency-fixed = Fixed advisories
dependency-unchanged = Unchanged advisories
dependency-added = Added dependencies
dependency-removed = Removed dependencies
dependency-incomparable = Incomparable dependencies
fetched-format = %b %-d, %Y, %-I:%M %p
fetched-unavailable = timestamp unavailable
dependency-version-current = Current
dependency-version-wanted = Wanted
dependency-version-latest = Latest
dependency-versions-title = Versions
dependency-timeline-title = Release timeline
dependency-changelog-title = Changelog
dependency-changelog-unavailable = No changelog is available for this package
dependency-why-title = Why it is here
dependency-policy-cards-title = Update policy
dependency-policy-cards-none = No update policy applies to this package
dependency-policy-kind-defer = Defer
dependency-policy-kind-skip = Skip
dependency-policy-kind-stay = Stay on major
dependency-policy-reason-label = Reason
dependency-policy-reason-placeholder = Why is this update held back?
dependency-policy-accept-reason-placeholder = Why is this risk accepted?
dependency-policy-scope-label = Scope
dependency-policy-scope-repository = Whole repository
dependency-policy-scope-manifest = This manifest only
dependency-policy-duration-label = Duration
dependency-policy-waiver-title = Advisory waiver
dependency-policy-waiver-reason-placeholder = Why are these advisories acceptable for now?
dependency-policy-waiver-ack = I accept the risk of these advisories
dependency-policy-hint-ready = Ready to save.
dependency-policy-missing-reason = a reason
dependency-policy-missing-waiver-reason = a waiver reason
dependency-policy-missing-ack = the exposure acknowledgement
dependency-policy-missing-expiry-cap = an expiry within 30 days
dependency-policy-date-placeholder = Custom date YYYY-MM-DD
dependency-policy-missing-date = a date as YYYY-MM-DD
dependency-policy-missing-future-expiry = a future expiry
dependency-policy-missing-expiry-horizon = an expiry within 3650 days
dependency-policy-kind-waiver = Waiver
dependency-policy-accept-risk = Accept risk…
dependency-policy-waiver-cap-note = Hard maximum 30 days. Recorded as an osv-scanner ignoreUntil entry.
dependency-policy-waiver-bound = Removing the policy it belongs to also removes this waiver.
dependency-policy-no-target = Select a package with a known latest version first
dependency-policy-stay-unavailable = No major update is available to stay on
dependency-policy-incomplete = The policy form is incomplete
dependency-policy-stale = The policy list changed; select the package again
dependency-policy-open-failed = Dependency policy form could not be opened
dependency-policy-day-unrepresentable = The new expiry day is out of range
job-removing-dependency-policy = Removing dependency policy
job-extending-dependency-policy = Extending dependency policy
dependency-policy-save = Save policy
dependency-policy-saved = Dependency policy saved
dependency-policy-removed = Dependency policy removed
job-saving-dependency-cooldown = Saving dependency cooldown
dependency-cooldown-saved = Dependency cooldown saved
dependency-cooldown-save-failed = Dependency cooldown could not be saved
dependency-policy-save-failed = Dependency policy could not be saved
dependency-policy-remove-failed = Dependency policy could not be removed
dependency-policy-extend-failed = Dependency policy could not be extended
dependency-policy-identity-missing = Set a Git author identity before saving a dependency policy
job-saving-dependency-policy = Saving dependency policy
dependency-changelog-incomplete = Incomplete
dependency-changelog-incomplete-about-0 = Some releases or their dates are missing here.
dependency-changelog-incomplete-about-1 = npm gives dates only with a hold time set and not for very large packages; offline, nothing is looked up.
dependency-changelog-incomplete-about-2 = Pre-releases, withdrawn releases and releases without a date are not listed.
dependency-advisory-fixed-in = fixed in
dependency-advisory-open-failed = Could not open the advisory in the browser
dependency-corpus-fetched = Fetched at: {$label}
dependency-policies-heading = Policies ({$count}, by expiry)
dependency-policy-days-left = {$days} d left
dependency-advisories-heading = Advisories {$count} on current
dependency-timeline-cooldown-ends = cooldown ends {$date}
dependency-timeline-fixes = fixes {$id}
dependency-changelog-downgrade = {$from} → {$to} · {$kind} downgrade
dependency-changelog-hidden = {$count ->
    [one] 1 earlier release not shown
   *[other] {$count} earlier releases not shown
}
dependency-manifests-more = and {$count} more
dependency-changelog-update = {$current} → {$latest} · {$kind} update
dependency-policy-waiver-headline = Waiver for {$advisory}
dependency-why-direct = Declared directly in {$manifest}
dependency-count = { $count ->
    [one] { $count } dependency
   *[other] { $count } dependencies
}
advisory-count = { $count ->
    [one] { $count } advisory
   *[other] { $count } advisories
}
dependency-unresolved = { $declared } (unresolved)
dependency-within-constraint = Within constraint
dependency-latest-stable = Latest stable
dependency-record-count = { $count ->
    [one] { $count } record
   *[other] { $count } records
}
dependency-bytes-of = { $bytes } of { $budget } bytes
dependency-freshness = Freshness: { $freshness }
dependency-used-by-count = { $count ->
    [one] Used by { $count } package in this workspace
   *[other] Used by { $count } packages in this workspace
}
dependency-requirement-line = requirement { $requirement }
dependency-defer-for = { $defer } { $latest } for…
dependency-stay-on = Stay on { $series }
dependency-policy-extend = Extend
dependency-policy-remove = Remove
dependency-policy-needs = Needs { $missing }.
dependency-first-more = { $first } (+{ $more } more)
dependency-security-rated = Security: fixes { $id } ({ $severity })
dependency-security-fixes = Security: fixes { $id }
dependency-until = Until { $date } · { $days } d
dependency-extended-to = Dependency policy extended to { $day }
dependency-card-step-patch = Patch
dependency-card-step-minor = Small step
dependency-card-step-major = Large step
dependency-card-step-back = Back to an older version
dependency-card-fixes = { $count ->
    [one] Fixes 1 known problem
   *[other] Fixes { $count } known problems
}
dependency-card-fixed-in = fixed in { $versions }
dependency-card-clean = No known problem
dependency-card-clean-date = as of { $date }
dependency-card-unchecked = Not checked yet
dependency-card-reason-offline = Offline, no data on this computer
dependency-card-reason-version = The version cannot be read
dependency-card-reason-package = No data for this package
dependency-card-licence-unchanged = { $licence }, unchanged
dependency-card-released = Released { $age }
dependency-card-locked = locked: { $version }
