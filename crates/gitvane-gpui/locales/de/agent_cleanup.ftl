kept-group = Aufbewahrte Worktrees
kept-empty = Keine aufbewahrten Worktrees
kept-open = Öffnen
kept-discard = Verwerfen
kept-discard-title = Diesen Worktree verwerfen
kept-discard-warning = Der Worktree-Ordner wird entfernt. Vorher wird er noch einmal geprüft. Liegt etwas nur dort, bleibt er erhalten.
kept-nothing = Nichts, das nur hier liegt
kept-in-use = In Verwendung
kept-has-work = Hat ungesicherte Arbeit
kept-unchecked = Nicht geprüft
job-loading-cleanup = Aufbewahrte Worktrees werden geladen
job-discarding-kept = Worktree wird verworfen
cleanup-load-failed = Die aufbewahrten Worktrees konnten nicht geladen werden
kept-discard-failed = Der Worktree wurde nicht verworfen
agent-kept-commits = { $count ->
    [one] { $count } Commit
   *[other] { $count } Commits
}
agent-kept-files = { $count ->
    [one] { $count } geänderter oder neuer Eintrag
   *[other] { $count } geänderte oder neue Einträge
}
agent-kept-ignored = { $count ->
    [one] { $count } ignorierter Eintrag
   *[other] { $count } ignorierte Einträge
}
agent-kept-nested = ein verschachteltes Repository oder Submodule
agent-kept-operation = ein nicht abgeschlossener Vorgang
agent-kept-and = { $first } und { $second }
agent-kept-only-here = { $held } nur hier
